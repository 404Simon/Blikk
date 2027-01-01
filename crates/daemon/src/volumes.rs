use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use blikk_core::item::Place;
use rustix::event::{PollFd, PollFlags, poll};

use crate::hub::Hub;

const MOUNTS: &str = "/proc/self/mountinfo";
const IDENTIFIERS: &str = "/dev/disk/by-uuid";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mount {
    point: PathBuf,
    source: PathBuf,
}

pub(crate) fn watch(hub: &Arc<Hub>) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let mounts = File::open(MOUNTS)?;
    thread::spawn(move || {
        loop {
            let mut files = [PollFd::new(&mounts, PollFlags::PRI)];
            match poll(&mut files, None) {
                Ok(_) => hub.mounts_changed(),
                Err(rustix::io::Errno::INTR) => {}
                Err(error) => {
                    tracing::error!("drives are not watched anymore: {error}");
                    return;
                }
            }
        }
    });
    Ok(())
}

pub(crate) fn resolve(place: &Place) -> Option<PathBuf> {
    match place {
        Place::Folder(folder) => folder.is_dir().then(|| folder.clone()),
        Place::Drive { volume, folder } => mounts()
            .ok()?
            .into_iter()
            .filter(|mount| identifier(&mount.source).as_ref() == Some(volume))
            .map(|mount| mount.point.join(folder))
            .find(|root| root.is_dir()),
    }
}

pub(crate) fn place_of(folder: &Path) -> io::Result<Place> {
    let folder = folder.canonicalize()?;
    let home = env::var_os("HOME").map_or_default(PathBuf::from);
    let mount = mounts()?
        .into_iter()
        .filter(|mount| folder.starts_with(&mount.point))
        .max_by_key(|mount| mount.point.components().count())
        .filter(|mount| !home.starts_with(&mount.point));
    let drive = mount.and_then(|mount| {
        Some(Place::Drive {
            volume: identifier(&mount.source)?,
            folder: folder.strip_prefix(&mount.point).ok()?.to_owned(),
        })
    });
    Ok(drive.unwrap_or(Place::Folder(folder)))
}

fn mounts() -> io::Result<Vec<Mount>> {
    Ok(parse(&fs::read(MOUNTS)?))
}

fn identifier(source: &Path) -> Option<String> {
    let device = source.canonicalize().ok()?;
    fs::read_dir(IDENTIFIERS).ok()?.find_map(|entry| {
        let entry = entry.ok()?;
        let is_same = entry.path().canonicalize().ok()? == device;
        is_same.then(|| entry.file_name().into_string().ok())?
    })
}

fn parse(mountinfo: &[u8]) -> Vec<Mount> {
    mountinfo
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let fields: Vec<_> = line.split(|byte| *byte == b' ').collect();
            let separator = fields.iter().position(|field| *field == b"-")?;
            Some(Mount {
                point: unescape(fields.get(4)?),
                source: unescape(fields.get(separator + 2)?),
            })
        })
        .collect()
}

fn unescape(field: &[u8]) -> PathBuf {
    let mut bytes = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((first, after)) = rest.split_first() {
        let escaped = after
            .first_chunk::<3>()
            .filter(|_| *first == b'\\')
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        if let Some(byte) = escaped {
            bytes.push(byte);
            rest = after.get(3..).unwrap_or_default();
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    OsString::from_vec(bytes).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts_are_read_with_their_escaped_names() {
        let mounts = parse(
            b"36 35 8:17 / /run/media/ada/My\\040Drive rw,nosuid shared:1 master:2 - vfat /dev/sdb1 rw\n\
              22 1 0:20 / /proc rw - proc proc rw\nbroken line\n",
        );

        let drive = Mount {
            point: "/run/media/ada/My Drive".into(),
            source: "/dev/sdb1".into(),
        };
        assert_eq!(mounts.len(), 2);
        assert_eq!(mounts[0], drive);
    }

    #[test]
    fn a_folder_in_the_home_folder_is_not_on_a_drive() {
        let home = PathBuf::from(env::var_os("HOME").unwrap());

        assert_eq!(
            place_of(&home).unwrap(),
            Place::Folder(home.canonicalize().unwrap())
        );
    }
}
