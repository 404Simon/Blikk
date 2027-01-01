use std::collections::HashMap;
use std::convert::Infallible;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use blikk_core::fingerprint::Fingerprint;
use blikk_library::class::{Class, kind};
use blikk_library::scan::is_hidden;
use futures_executor::{block_on, block_on_stream};
use jiff::civil;
use jiff::tz::TimeZone;
use mtp_rs::mtp::{
    ByteRange, DateTime, Error as MtpError, FileDownload, HotplugEvent, MtpDevice, MtpDeviceInfo,
    ObjectHandle, ObjectInfo, Storage, watch_devices,
};

#[cfg(feature = "emulator")]
use crate::emulator;
use crate::source::{Error, Listing, Result, Source, SourceFile};

const APPLE: u16 = 0x05ac;
const SECOND: i64 = 1_000_000_000;
const PRIVATE: [&str; 2] = ["Android/data", "Android/obb"];
const CANCEL_WITHIN: Duration = Duration::from_secs(5);
const LARGEST_PREVIEW: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connected {
    pub id: String,
    pub name: String,
    pub location: u64,
}

impl From<MtpDeviceInfo> for Connected {
    fn from(device: MtpDeviceInfo) -> Self {
        let serial = device.serial_number.unwrap_or_default();
        let name = [device.product, device.manufacturer]
            .into_iter()
            .flatten()
            .map(|name| name.replace('_', " ").trim().to_owned())
            .find(|name| !name.is_empty());
        Self {
            id: format!("{:04x}:{serial}", device.vendor_id),
            name: name.unwrap_or_else(|| "Phone".to_owned()),
            location: device.location_id,
        }
    }
}

pub fn watch(on_change: &mut dyn FnMut(&[Connected])) -> Result<Infallible> {
    #[cfg(feature = "emulator")]
    return emulator::watch(&mut |phone| on_change(phone.map(Connected::from).as_slice()));
    #[cfg(not(feature = "emulator"))]
    follow(on_change)
}

#[cfg_attr(
    feature = "emulator",
    expect(dead_code, reason = "emulated phones have no USB port")
)]
fn follow(on_change: &mut dyn FnMut(&[Connected])) -> Result<Infallible> {
    let mut connected = Vec::<Connected>::new();
    for event in block_on_stream(watch_devices().map_err(explain)?) {
        match event {
            HotplugEvent::Arrived(device) if device.vendor_id != APPLE => {
                connected.push(device.into());
            }
            HotplugEvent::Arrived(_) => {}
            HotplugEvent::Left(device) => {
                connected.retain(|phone| phone.location != device.location_id);
            }
        }
        on_change(&connected);
    }
    Err(Error::Disconnected)
}

pub struct Phone {
    device: MtpDevice,
    storages: Vec<Storage>,
    objects: HashMap<PathBuf, Object>,
}

#[derive(Clone, Copy)]
struct Object {
    storage: usize,
    handle: ObjectHandle,
}

struct Folder {
    path: PathBuf,
    storage: usize,
    handle: Option<ObjectHandle>,
}

impl Phone {
    pub fn open(location: u64) -> Result<Self> {
        #[cfg(feature = "emulator")]
        emulator::plug_in_again();
        let device = block_on(MtpDevice::open_by_location(location)).map_err(explain)?;
        Ok(Self {
            device,
            storages: Vec::new(),
            objects: HashMap::new(),
        })
    }

    fn children(&self, folder: &Folder) -> std::result::Result<Children, MtpError> {
        let Some(storage) = self.storages.get(folder.storage) else {
            return Err(MtpError::NotFound);
        };
        let found = block_on(storage.collect_objects(folder.handle))?;
        Ok(Children {
            objects: found.objects,
            is_complete: found.skipped.is_empty(),
        })
    }

    fn root(&self, storage: usize) -> PathBuf {
        let name = self
            .storages
            .get(storage)
            .map(|storage| storage.info().description.as_str());
        let name = name.filter(|name| is_name(name)).unwrap_or("Storage");
        let is_taken = |other: &Storage| other.info().description == name;
        if self.storages.iter().take(storage).any(is_taken) {
            format!("{name} {}", storage + 1).into()
        } else {
            name.into()
        }
    }

    fn find(&self, path: &Path) -> Option<Object> {
        let storage = (0..self.storages.len()).find(|index| path.starts_with(self.root(*index)))?;
        let root = self.root(storage);
        let mut folder = Folder {
            path: root.clone(),
            storage,
            handle: None,
        };
        for name in path.strip_prefix(root).ok()? {
            let children = self.children(&folder).ok()?;
            let is_named = |object: &&ObjectInfo| object.filename.as_str() == name;
            folder.handle = Some(children.objects.iter().find(is_named)?.handle);
        }
        Some(Object {
            storage,
            handle: folder.handle?,
        })
    }

    fn with<T>(
        &mut self,
        file: &SourceFile,
        act: impl Fn(&Storage, ObjectHandle) -> std::result::Result<T, MtpError>,
    ) -> Result<T> {
        let object = self.objects.get(&file.path).copied();
        let object = object.ok_or(MtpError::NotFound);
        let attempt = |object: Object| {
            let storage = self.storages.get(object.storage);
            act(storage.ok_or(MtpError::NotFound)?, object.handle)
        };
        match object.and_then(attempt) {
            Err(MtpError::StaleHandle | MtpError::NotFound) => {}
            result => return result.map_err(explain),
        }
        let object = self.find(&file.path).ok_or(Error::Changed)?;
        let result = attempt(object).map_err(explain);
        self.objects.insert(file.path.clone(), object);
        result
    }
}

struct Children {
    objects: Vec<ObjectInfo>,
    is_complete: bool,
}

impl Source for Phone {
    fn is_locked(&mut self) -> Result<bool> {
        self.storages = block_on(self.device.storages()).map_err(explain)?;
        Ok(self.storages.is_empty())
    }

    fn list(&mut self, on_found: &mut dyn FnMut(u64) -> Result<()>) -> Result<Listing> {
        let mut listing = Listing::default();
        let mut objects = HashMap::new();
        let mut folders: Vec<_> = (0..self.storages.len())
            .map(|storage| Folder {
                path: self.root(storage),
                storage,
                handle: None,
            })
            .collect();
        while let Some(folder) = folders.pop() {
            let children = match self.children(&folder) {
                Ok(children) => children,
                Err(MtpError::NotFound | MtpError::StaleHandle) => continue,
                Err(error) => match explain(error) {
                    error if error.ends_the_import() => return Err(error),
                    _unreadable => {
                        listing.left_out.unreadable.push(folder.path);
                        continue;
                    }
                },
            };
            if !children.is_complete {
                listing.left_out.unreadable.push(folder.path.clone());
            }
            for object in children.objects {
                if is_hidden(OsStr::new(&object.filename)) {
                    continue;
                }
                let path = folder.path.join(&object.filename);
                if !is_name(&object.filename) {
                    listing.left_out.unreadable.push(path);
                } else if object.is_folder() {
                    if !PRIVATE.iter().any(|private| path.ends_with(private)) {
                        folders.push(Folder {
                            path,
                            storage: folder.storage,
                            handle: Some(object.handle),
                        });
                    }
                } else if Class::of(&path).is_some() {
                    let known = Object {
                        storage: folder.storage,
                        handle: object.handle,
                    };
                    if objects.insert(path.clone(), known).is_none() {
                        listing.files.push(SourceFile {
                            path,
                            bytes: object.size,
                            modified: object.modified.and_then(nanoseconds),
                        });
                    }
                } else {
                    *listing.left_out.kinds.entry(kind(&path)).or_default() += 1;
                }
            }
            on_found(u64::try_from(listing.files.len()).unwrap_or(u64::MAX))?;
        }
        self.objects = objects;
        Ok(listing)
    }

    fn read(
        &mut self,
        file: &SourceFile,
        on_bytes: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut download = self.with(file, |storage, handle| {
            block_on(storage.download(handle, ByteRange::Full))
        })?;
        if download.modified().and_then(nanoseconds) != file.modified {
            return Err(Error::Changed);
        }
        let result = receive(&mut download, on_bytes);
        if result.is_err() {
            block_on(download.cancel(CANCEL_WITHIN)).map_err(explain)?;
        }
        result
    }

    fn fingerprint(&mut self, file: &SourceFile) -> Result<Fingerprint> {
        self.with(file, |storage, handle| {
            Fingerprint::of(file.bytes, |offset, length| {
                let wanted = u32::try_from(length).unwrap_or(u32::MAX);
                if wanted == 0 {
                    return Ok(Vec::new());
                }
                block_on(storage.read_range(handle, offset, wanted))
            })
        })
    }

    fn preview(&mut self, file: &SourceFile) -> Result<Vec<u8>> {
        let is_video = Class::of(&file.path) == Some(Class::Video);
        if !is_video && file.bytes > LARGEST_PREVIEW {
            return Err(Error::Unreadable(
                "it is too large for a preview".to_owned(),
            ));
        }
        self.with(file, |storage, handle| {
            if is_video {
                block_on(storage.thumbnail(handle))
            } else {
                block_on(storage.download_to_vec(handle))
            }
        })
    }
}

fn receive(
    download: &mut FileDownload,
    on_bytes: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    while let Some(bytes) = block_on(download.next_chunk()) {
        on_bytes(&bytes.map_err(explain)?)?;
    }
    Ok(())
}

fn is_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(part)) if part == name) && parts.next().is_none()
}

fn nanoseconds(time: DateTime) -> Option<i64> {
    let seconds = if let Some(seconds) = time.to_unix_seconds() {
        seconds
    } else {
        let small = |number: u8| i8::try_from(number).ok();
        civil::DateTime::new(
            i16::try_from(time.year).ok()?,
            small(time.month)?,
            small(time.day)?,
            small(time.hour)?,
            small(time.minute)?,
            small(time.second)?,
            0,
        )
        .ok()?
        .to_zoned_datetime(TimeZone::system())
        .ok()?
        .timestamp()
        .as_second()
    };
    seconds.checked_mul(SECOND)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "this turns every error of the library, now and later, into one of ours"
)]
fn explain(error: MtpError) -> Error {
    match error {
        MtpError::Disconnected | MtpError::NoDevice => Error::Disconnected,
        MtpError::ExclusiveAccess => Error::InUse,
        MtpError::PermissionDenied => Error::Forbidden,
        MtpError::DeviceReset | MtpError::Timeout => Error::Unresponsive,
        MtpError::StaleHandle | MtpError::NotFound => Error::Changed,
        other => Error::unreadable(&other),
    }
}
