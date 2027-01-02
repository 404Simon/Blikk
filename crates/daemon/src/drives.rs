use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use blikk_log::Repeated;
use crossbeam_channel::{Receiver, RecvTimeoutError, unbounded};
use futures_util::StreamExt;
use zbus::fdo::{ManagedObjects, ObjectManagerProxy};
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Variant, proxy};

use crate::hub::Hub;

const SERVICE: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const QUIET: Duration = Duration::from_millis(200);
const RETRY: Duration = Duration::from_secs(5);
const MOUNT_AGAIN: Duration = Duration::from_secs(60);
const DESKTOP_MOUNTS_WITHIN: Duration = Duration::from_secs(4);

#[proxy(
    interface = "org.freedesktop.UDisks2.Filesystem",
    default_service = "org.freedesktop.UDisks2"
)]
trait Filesystem {
    async fn mount(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<String>;
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("this drive is not connected")]
    Gone,
    #[error("could not open the drive: {0}")]
    Bus(#[from] zbus::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Filesystem {
    object: OwnedObjectPath,
    pub(crate) volume: String,
    pub(crate) name: String,
    pub(crate) is_removable: bool,
    mounted_at: Option<PathBuf>,
}

#[derive(Clone)]
pub(crate) struct Drives {
    connection: Connection,
}

impl Drives {
    pub(crate) fn connect() -> zbus::Result<Self> {
        let connection = zbus::block_on(Connection::system())?;
        Ok(Self { connection })
    }

    pub(crate) fn folder_of(&self, volume: &str) -> Result<Option<PathBuf>, Error> {
        Ok(self.find(volume)?.mounted_at)
    }

    pub(crate) fn open(&self, volume: &str) -> Result<PathBuf, Error> {
        let filesystem = self.find(volume)?;
        match filesystem.mounted_at {
            Some(folder) => Ok(folder),
            None => Ok(self.mount(&filesystem.object, true)?),
        }
    }

    fn find(&self, volume: &str) -> Result<Filesystem, Error> {
        self.survey()?
            .into_iter()
            .find(|filesystem| filesystem.volume == volume)
            .ok_or(Error::Gone)
    }

    fn survey(&self) -> zbus::Result<Vec<Filesystem>> {
        zbus::block_on(async {
            let manager = ObjectManagerProxy::new(&self.connection, SERVICE, ROOT).await?;
            Ok(filesystems(manager.get_managed_objects().await?))
        })
    }

    fn mount(&self, object: &OwnedObjectPath, may_ask: bool) -> zbus::Result<PathBuf> {
        zbus::block_on(async {
            let filesystem = FilesystemProxy::new(&self.connection, object).await?;
            let options = HashMap::from([("auth.no_user_interaction", Variant::from(!may_ask))]);
            filesystem.mount(options).await.map(PathBuf::from)
        })
    }

    async fn changes(&self) -> zbus::Result<MessageStream> {
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(SERVICE)
            .path_namespace(ROOT)
            .build()?;
        MessageStream::for_match_rule(rule, &self.connection, None).await
    }
}

pub(crate) fn watch(hub: &Arc<Hub>) {
    let Some(drives) = hub.drives.clone() else {
        return;
    };
    let hub = Arc::clone(hub);
    thread::spawn(move || {
        let mut failures = Repeated::default();
        loop {
            let Err(error) = follow(&hub, &drives);
            failures.warn(format!("drives are not followed: {error}"));
            thread::sleep(RETRY);
        }
    });
}

fn listen(drives: &Drives) -> zbus::Result<Receiver<()>> {
    let (sender, changes) = unbounded();
    let mut stream = zbus::block_on(drives.changes())?;
    thread::spawn(move || {
        zbus::block_on(async {
            while stream.next().await.is_some() {
                if sender.send(()).is_err() {
                    return;
                }
            }
        });
    });
    Ok(changes)
}

fn follow(hub: &Hub, drives: &Drives) -> Result<Infallible, Box<dyn std::error::Error>> {
    let changes = listen(drives)?;
    let mut patience = Patience::default();
    let mut failures = Repeated::default();
    loop {
        let present = drives.survey()?;
        hub.set_drives(&present)?;
        let known = hub.known_volumes();
        let now = Instant::now();
        for filesystem in patience.overdue(now, &present, &known) {
            match drives.mount(&filesystem.object, false) {
                Ok(folder) => tracing::info!("mounted {} at {}", filesystem.name, folder.display()),
                Err(error) => {
                    failures.warn(format!("could not mount {}: {error}", filesystem.name));
                    patience.try_again(&filesystem.object, now + MOUNT_AGAIN);
                }
            }
        }
        let change = match patience.deadline() {
            Some(deadline) => changes.recv_deadline(deadline),
            None => changes.recv().map_err(Into::into),
        };
        match change {
            Ok(()) => while changes.recv_timeout(QUIET).is_ok() {},
            Err(RecvTimeoutError::Timeout) => {}
            Err(error @ RecvTimeoutError::Disconnected) => return Err(error.into()),
        }
    }
}

#[derive(Default)]
struct Patience {
    waiting: HashMap<OwnedObjectPath, Instant>,
    settled: HashSet<OwnedObjectPath>,
}

impl Patience {
    fn overdue<'a>(
        &mut self,
        now: Instant,
        present: &'a [Filesystem],
        known: &HashSet<String>,
    ) -> Vec<&'a Filesystem> {
        let is_present = |object: &OwnedObjectPath| {
            present
                .iter()
                .any(|filesystem| filesystem.object == *object)
        };
        self.waiting.retain(|object, _| is_present(object));
        self.settled.retain(is_present);
        let mut overdue = Vec::new();
        for filesystem in present {
            let object = &filesystem.object;
            if self.settled.contains(object) {
                continue;
            }
            let is_late = *self
                .waiting
                .entry(object.clone())
                .or_insert(now + DESKTOP_MOUNTS_WITHIN)
                <= now;
            if filesystem.mounted_at.is_some() || is_late {
                self.waiting.remove(object);
                self.settled.insert(object.clone());
            }
            if filesystem.mounted_at.is_none() && is_late && known.contains(&filesystem.volume) {
                overdue.push(filesystem);
            }
        }
        overdue
    }

    fn try_again(&mut self, object: &OwnedObjectPath, at: Instant) {
        self.settled.remove(object);
        self.waiting.insert(object.clone(), at);
    }

    fn deadline(&self) -> Option<Instant> {
        self.waiting.values().min().copied()
    }
}

fn filesystems(mut objects: ManagedObjects) -> Vec<Filesystem> {
    let models: HashMap<_, _> = objects
        .iter()
        .filter_map(|(object, interfaces)| {
            let drive = interfaces.get(DRIVE)?;
            let model = format!("{} {}", text(drive, "Vendor"), text(drive, "Model"));
            Some((object.clone(), model.trim().to_owned()))
        })
        .collect();
    let mut found: Vec<_> = objects
        .iter_mut()
        .filter_map(|(object, interfaces)| {
            let points = interfaces.get_mut(FILESYSTEM)?.remove("MountPoints");
            let block = interfaces.get(BLOCK)?;
            let volume = text(block, "IdUUID");
            if volume.is_empty() || flag(block, "HintIgnore") {
                return None;
            }
            let model = block
                .get("Drive")
                .and_then(|drive| OwnedObjectPath::try_from(drive.clone()).ok())
                .and_then(|drive| models.get(&drive))
                .map_or("", String::as_str);
            let name = [text(block, "HintName"), text(block, "IdLabel"), model]
                .into_iter()
                .find(|name| !name.is_empty())
                .unwrap_or(volume);
            Some(Filesystem {
                object: object.clone(),
                volume: volume.to_owned(),
                name: name.to_owned(),
                is_removable: !flag(block, "HintSystem"),
                mounted_at: points.and_then(first_folder),
            })
        })
        .collect();
    found.sort_by(|one, other| one.object.cmp(&other.object));
    found
}

fn text<'a>(properties: &'a HashMap<String, OwnedVariant>, name: &str) -> &'a str {
    properties
        .get(name)
        .and_then(|value| <&str>::try_from(value).ok())
        .unwrap_or_default()
}

fn flag(properties: &HashMap<String, OwnedVariant>, name: &str) -> bool {
    properties
        .get(name)
        .is_some_and(|value| bool::try_from(value).unwrap_or_default())
}

fn first_folder(points: OwnedVariant) -> Option<PathBuf> {
    let mut point = Vec::<Vec<u8>>::try_from(points).ok()?.into_iter().next()?;
    point.retain(|byte| *byte != 0);
    Some(Path::new(&OsString::from_vec(point)).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filesystem(object: &str, mounted_at: Option<&str>) -> Filesystem {
        Filesystem {
            object: OwnedObjectPath::try_from(format!("{ROOT}/{object}")).unwrap(),
            volume: object.to_owned(),
            name: object.to_owned(),
            is_removable: true,
            mounted_at: mounted_at.map(PathBuf::from),
        }
    }

    fn overdue(
        patience: &mut Patience,
        now: Instant,
        present: &[Filesystem],
        known: &HashSet<String>,
    ) -> String {
        let overdue = patience.overdue(now, present, known).into_iter();
        overdue
            .map(|filesystem| filesystem.volume.as_str())
            .collect()
    }

    fn late(start: Instant) -> Instant {
        start + DESKTOP_MOUNTS_WITHIN
    }

    #[test]
    fn a_known_drive_is_mounted_once_when_nobody_else_does() {
        let (mut patience, start) = (Patience::default(), Instant::now());
        let present = [filesystem("known", None), filesystem("unknown", None)];
        let known = HashSet::from(["known".to_owned()]);

        assert_eq!(overdue(&mut patience, start, &present, &known), "");
        assert_eq!(patience.deadline(), Some(late(start)));
        assert_eq!(
            overdue(&mut patience, late(start), &present, &known),
            "known"
        );
        assert_eq!(overdue(&mut patience, late(start), &present, &known), "");
        assert_eq!(patience.deadline(), None);
    }

    #[test]
    fn a_drive_that_could_not_be_mounted_is_tried_again() {
        let (mut patience, start) = (Patience::default(), Instant::now());
        let present = [filesystem("known", None)];
        let known = HashSet::from(["known".to_owned()]);
        overdue(&mut patience, start, &present, &known);
        let tried = late(start);
        assert_eq!(overdue(&mut patience, tried, &present, &known), "known");

        let again = tried + MOUNT_AGAIN;
        patience.try_again(&present[0].object, again);
        assert_eq!(overdue(&mut patience, tried, &present, &known), "");
        assert_eq!(patience.deadline(), Some(again));
        assert_eq!(overdue(&mut patience, again, &present, &known), "known");
    }

    #[test]
    fn an_ejected_drive_stays_ejected_until_it_is_plugged_in_again() {
        let (mut patience, start) = (Patience::default(), Instant::now());
        let known = HashSet::from(["known".to_owned()]);
        let mounted = [filesystem("known", Some("/media/known"))];
        let ejected = [filesystem("known", None)];

        assert_eq!(overdue(&mut patience, start, &mounted, &known), "");
        let later = late(late(start));
        assert_eq!(overdue(&mut patience, later, &ejected, &known), "");

        assert_eq!(overdue(&mut patience, later, &[], &known), "");
        assert_eq!(overdue(&mut patience, later, &ejected, &known), "");
        assert_eq!(
            overdue(&mut patience, late(later), &ejected, &known),
            "known"
        );
    }

    #[test]
    fn a_drive_that_the_desktop_mounts_in_time_is_left_alone() {
        let (mut patience, start) = (Patience::default(), Instant::now());
        let known = HashSet::from(["known".to_owned()]);

        let plugged = [filesystem("known", None)];
        assert_eq!(overdue(&mut patience, start, &plugged, &known), "");
        let mounted = [filesystem("known", Some("/media/known"))];
        assert_eq!(overdue(&mut patience, start, &mounted, &known), "");
        assert_eq!(patience.deadline(), None);
    }
}
