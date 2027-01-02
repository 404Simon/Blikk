use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::convert::Infallible;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;
use std::{iter, thread};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::Device;
use blikk_core::scanned::Scanned;
use blikk_library::class::{Class, kind};
use blikk_library::scan::is_hidden;
use futures_executor::{block_on, block_on_stream};
use futures_timer::Delay;
use futures_util::future::{Either, select};
use jiff::civil;
use jiff::tz::TimeZone;
use mtp_rs::mtp::{
    ByteRange, DateTime, DownloadPacing, Error as MtpError, FileDownload, HotplugEvent,
    ListingItem, MtpDevice, MtpDeviceInfo, ObjectHandle, ObjectInfo, Storage, watch_devices,
};

#[cfg(feature = "emulator")]
use crate::emulator;
use crate::excerpt::{Excerpt, FIRST_PICTURE, FIRST_SECONDS};
use crate::phone::{Connected, OnChange, is_name};
use crate::process::Address;
use crate::source::{
    Error, Extent, Listing, Moment, Obstacle, Result, Source, SourceFile, size, whole,
};

const APPLE: u16 = 0x05ac;
const SECOND: i64 = 1_000_000_000;
const LARGEST_HEADER: u64 = 128 * 1024;
const WINDOW: DownloadPacing = DownloadPacing::MaxCancelDelay(Duration::from_millis(500));
const CANCEL_WITHIN: Duration = Duration::from_secs(5);
const ANSWER_WITHIN: Duration = Duration::from_secs(2);
const NOTICED_WITHIN: Duration = Duration::from_millis(500);

impl From<MtpDeviceInfo> for Connected {
    fn from(device: MtpDeviceInfo) -> Self {
        let location = device.location_id;
        let serial = device
            .serial_number
            .filter(|serial| !serial.trim().is_empty());
        let serial = serial.unwrap_or_else(|| format!("port {location:x}"));
        let name = [device.product, device.manufacturer]
            .into_iter()
            .flatten()
            .map(|name| name.replace('_', " ").trim().to_owned())
            .find(|name| !name.is_empty());
        Self {
            device: Device::Android {
                id: format!("{:04x}:{serial}", device.vendor_id),
            },
            name: name.unwrap_or_else(|| "Android".to_owned()),
            address: Address::Android { location },
        }
    }
}

pub fn watch(on_change: &mut OnChange) -> Result<Infallible> {
    #[cfg(feature = "emulator")]
    return emulator::android::watch(&mut |phone| on_change(phone.map(Connected::from).as_slice()));
    #[cfg(not(feature = "emulator"))]
    follow(on_change)
}

#[cfg_attr(
    feature = "emulator",
    expect(dead_code, reason = "emulated phones have no USB port")
)]
fn follow(on_change: &mut OnChange) -> Result<Infallible> {
    let mut connected = Vec::<Connected>::new();
    for event in block_on_stream(watch_devices().map_err(explain)?) {
        match event {
            HotplugEvent::Arrived(device) if device.vendor_id != APPLE => {
                let port = device.location_id;
                let mut phone = Connected::from(device);
                let is_taken = connected.iter().any(|other| other.device == phone.device);
                if let Device::Android { id } = &mut phone.device
                    && is_taken
                {
                    *id = format!("{id} port {port:x}");
                }
                connected.push(phone);
            }
            HotplugEvent::Arrived(_) => {}
            HotplugEvent::Left(device) => {
                let gone = Address::Android {
                    location: device.location_id,
                };
                connected.retain(|phone| phone.address != gone);
            }
        }
        on_change(&connected);
    }
    Err(Error::Disconnected)
}

type Reached = (MtpDevice, Vec<Storage>);
type Reaching = Pin<Box<dyn Future<Output = std::result::Result<Reached, MtpError>>>>;

fn connect(location: u64) -> Reaching {
    #[cfg(feature = "emulator")]
    if emulator::android::is_silent() {
        return Box::pin(async {
            emulator::android::until_unplugged().await;
            Err(MtpError::Disconnected)
        });
    }
    Box::pin(async move { ask_for_storages(MtpDevice::open_by_location(location).await?).await })
}

pub(crate) async fn ask_for_storages(device: MtpDevice) -> std::result::Result<Reached, MtpError> {
    let storages = device.storages().await?;
    Ok((device, storages))
}

pub struct Android {
    location: u64,
    pub(crate) reaching: Reaching,
    volumes: Vec<Volume>,
    objects: HashMap<PathBuf, Object>,
    folders: HashMap<PathBuf, BTreeSet<PathBuf>>,
}

struct Volume {
    name: String,
    storage: Storage,
}

#[derive(Clone, Copy)]
struct Object {
    volume: usize,
    handle: ObjectHandle,
}

struct Folder {
    path: PathBuf,
    volume: usize,
    handle: Option<ObjectHandle>,
}

impl Folder {
    const fn root(volume: usize) -> Self {
        Self {
            path: PathBuf::new(),
            volume,
            handle: None,
        }
    }

    fn inside(&self, object: &ObjectInfo) -> Self {
        Self {
            path: self.path.join(&object.filename),
            volume: self.volume,
            handle: Some(object.handle),
        }
    }
}

impl Android {
    #[must_use]
    pub fn new(location: u64) -> Self {
        #[cfg(feature = "emulator")]
        let location = emulator::android::plug_in_again().unwrap_or(location);
        Self {
            location,
            reaching: connect(location),
            volumes: Vec::new(),
            objects: HashMap::new(),
            folders: HashMap::new(),
        }
    }

    fn find_volumes(&mut self) -> Result<Option<Obstacle>> {
        self.volumes.clear();
        let answer = block_on(select(&mut self.reaching, Delay::new(ANSWER_WITHIN)));
        let Either::Left((reached, _)) = answer else {
            return Ok(Some(Obstacle::Silent));
        };
        let (device, storages) = reached.map_err(explain)?;
        self.reaching = Box::pin(ask_for_storages(device));
        for storage in storages {
            let name = self.free_name(&storage.info().description);
            self.volumes.push(Volume { name, storage });
        }
        Ok(self.volumes.is_empty().then_some(Obstacle::Locked))
    }

    fn children(
        &self,
        folder: &Folder,
        on_object: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Children> {
        let volume = self.volumes.get(folder.volume).ok_or(Error::Changed)?;
        let listing = volume.storage.list_objects_stream(folder.handle);
        let mut listing = block_on(listing).map_err(explain)?;
        let mut children = Children {
            objects: Vec::with_capacity(listing.total()),
            is_complete: true,
        };
        while let Some(item) = block_on(listing.next()) {
            match item.map_err(explain)? {
                ListingItem::Object(object) => children.objects.push(object),
                ListingItem::Skipped(_) => children.is_complete = false,
            }
            on_object()?;
        }
        Ok(children)
    }

    fn find(&self, path: &Path) -> Result<Object> {
        let mut volumes = self.volumes.iter().enumerate();
        let (volume, inside) = volumes
            .find_map(|(index, volume)| Some((index, path.strip_prefix(&volume.name).ok()?)))
            .ok_or(Error::Changed)?;
        let found = self.follow(volume, inside, &mut || Ok(()))?;
        let handle = found.and_then(|found| found.handle);
        let handle = handle.ok_or(Error::Changed)?;
        Ok(Object { volume, handle })
    }

    fn follow(
        &self,
        volume: usize,
        path: &Path,
        on_object: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Option<Folder>> {
        let mut folder = Folder::root(volume);
        for name in path {
            let children = self.children(&folder, on_object)?;
            let is_named = |object: &&ObjectInfo| object.filename.as_str() == name;
            let Some(object) = children.objects.iter().find(is_named) else {
                return Ok(None);
            };
            folder = folder.inside(object);
        }
        Ok(Some(folder))
    }

    fn free_name(&self, description: &str) -> String {
        let name = if is_name(OsStr::new(description)) {
            description
        } else {
            "Storage"
        };
        let is_taken = |name: &String| self.volumes.iter().any(|volume| volume.name == *name);
        let numbered = (2_u32..).map(|number| format!("{name} {number}"));
        iter::once(name.to_owned())
            .chain(numbered)
            .find(|name| !is_taken(name))
            .unwrap_or_default()
    }

    fn with<T>(
        &mut self,
        file: &SourceFile,
        act: impl Fn(&Storage, ObjectHandle) -> std::result::Result<T, MtpError>,
    ) -> Result<T> {
        let object = self.objects.get(&file.path).copied();
        let object = object.ok_or(MtpError::NotFound);
        let attempt = |object: Object| {
            let volume = self.volumes.get(object.volume);
            act(&volume.ok_or(MtpError::NotFound)?.storage, object.handle)
        };
        match object.and_then(attempt) {
            Err(MtpError::StaleHandle | MtpError::NotFound) => {}
            result => return result.map_err(explain),
        }
        let object = self.find(&file.path)?;
        let result = attempt(object).map_err(explain);
        self.objects.insert(file.path.clone(), object);
        result
    }

    fn receive(
        &mut self,
        download: &mut FileDownload,
        on_moment: &mut dyn FnMut(Moment<'_>) -> Result<()>,
    ) -> Result<()> {
        while let Some(bytes) = block_on(download.next_chunk()) {
            on_moment(Moment::Bytes(&bytes.map_err(explain)?))?;
            if !download.holds_session() {
                on_moment(Moment::Pause(self))?;
            }
        }
        Ok(())
    }
}

struct Children {
    objects: Vec<ObjectInfo>,
    is_complete: bool,
}

impl Children {
    fn folders(&self) -> impl Iterator<Item = &ObjectInfo> {
        self.objects.iter().filter(|object| {
            let name = OsStr::new(&object.filename);
            object.is_folder() && is_name(name) && !is_hidden(name)
        })
    }
}

impl Source for Android {
    fn reach(&mut self) -> Result<Option<Obstacle>> {
        let found = self.find_volumes();
        if found.is_err() {
            self.reaching = connect(self.location);
        }
        match found {
            Err(Error::Unresponsive) => Ok(Some(Obstacle::Silent)),
            found => found,
        }
    }

    fn folders(
        &mut self,
        parent: &Path,
        on_found: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Vec<PathBuf>> {
        if let Some(known) = self.folders.get(parent) {
            return Ok(known.iter().cloned().collect());
        }
        let mut found = BTreeSet::new();
        for volume in 0..self.volumes.len() {
            let count = u64::try_from(found.len()).unwrap_or(u64::MAX);
            let on_object = &mut || on_found(count);
            if let Some(folder) = self.follow(volume, parent, on_object)? {
                let children = self.children(&folder, on_object)?;
                found.extend(children.folders().map(|child| folder.inside(child).path));
            }
        }
        self.folders.insert(parent.to_owned(), found.clone());
        Ok(found.into_iter().collect())
    }

    fn list(
        &mut self,
        scanned: &Scanned,
        on_found: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Listing> {
        let mut listing = Listing::default();
        let mut objects = HashMap::new();
        self.folders.clear();
        let mut waiting: Vec<_> = (0..self.volumes.len()).map(Folder::root).collect();
        while let Some(folder) = waiting.pop() {
            let volume = self.volumes.get(folder.volume).ok_or(Error::Changed)?;
            let place = Path::new(&volume.name).join(&folder.path);
            let found = size(&listing.files);
            let children = match self.children(&folder, &mut || on_found(found)) {
                Ok(children) => children,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(error) if error.ends_the_import() => return Err(error),
                Err(_unreadable) => {
                    listing.left_out.unreadable.push(place);
                    continue;
                }
            };
            if !children.is_complete {
                listing.left_out.unreadable.push(place.clone());
            }
            let inner: Vec<_> = children
                .folders()
                .map(|child| folder.inside(child))
                .collect();
            let known = self.folders.entry(folder.path.clone()).or_default();
            known.extend(inner.iter().map(|child| child.path.clone()));
            waiting.extend(
                inner
                    .into_iter()
                    .filter(|child| scanned.reaches(&child.path)),
            );
            if !scanned.includes(&folder.path) {
                continue;
            }
            for object in children.objects {
                let name = OsStr::new(&object.filename);
                let path = place.join(name);
                if is_hidden(name) || (object.is_folder() && is_name(name)) {
                    continue;
                }
                if !is_name(name) {
                    listing.left_out.unreadable.push(path);
                } else if Class::of(&path).is_some() {
                    let known = Object {
                        volume: folder.volume,
                        handle: object.handle,
                    };
                    match objects.entry(path.clone()) {
                        Entry::Vacant(free) => {
                            free.insert(known);
                            listing.files.push(SourceFile {
                                path,
                                bytes: object.size,
                                modified: object.modified.and_then(nanoseconds),
                            });
                        }
                        Entry::Occupied(_) => listing.left_out.unreadable.push(path),
                    }
                } else {
                    *listing.left_out.kinds.entry(kind(&path)).or_default() += 1;
                }
            }
        }
        self.objects = objects;
        Ok(listing)
    }

    fn read(
        &mut self,
        file: &SourceFile,
        on_moment: &mut dyn FnMut(Moment<'_>) -> Result<()>,
    ) -> Result<()> {
        let mut download = self.with(file, |storage, handle| {
            block_on(storage.download_with_pacing(handle, ByteRange::Full, WINDOW))
        })?;
        let modified = download.modified().and_then(nanoseconds);
        let is_same =
            download.size() == file.bytes && (file.modified.is_none() || file.modified == modified);
        let result = if is_same {
            self.receive(&mut download, on_moment)
        } else {
            Err(Error::Changed)
        };
        if result.is_err() {
            block_on(download.cancel(CANCEL_WITHIN)).map_err(explain)?;
            return result;
        }
        let now = self.with(file, |storage, handle| {
            block_on(storage.get_object_info(handle))
        })?;
        if (now.size, now.modified.and_then(nanoseconds)) == (file.bytes, modified) {
            Ok(())
        } else {
            Err(Error::Changed)
        }
    }

    fn fingerprint(&mut self, file: &SourceFile) -> Result<Fingerprint> {
        self.with(file, |storage, handle| {
            Fingerprint::of(file.bytes, |offset, length| {
                read_part(storage, handle, offset, length)
            })
        })
    }

    fn preview(&mut self, file: &SourceFile, extent: Extent) -> Result<Excerpt> {
        let is_video = Class::of(&file.path) == Some(Class::Video);
        let mut read = |offset, length| {
            self.with(file, |storage, handle| {
                read_part(storage, handle, offset, length)
            })
        };
        match extent {
            Extent::Beginning if is_video => Excerpt::of_video(file.bytes, FIRST_PICTURE, read),
            Extent::Beginning => read(0, file.bytes.min(LARGEST_HEADER)).map(Excerpt::whole),
            Extent::Enough if is_video => Excerpt::of_video(file.bytes, FIRST_SECONDS, read),
            Extent::Enough => whole(self, file),
            Extent::Part { at, length } => {
                read(at, length).map(|content| Excerpt::part(file.bytes, at, content))
            }
        }
    }

    fn is_connected(&self) -> bool {
        thread::sleep(NOTICED_WITHIN);
        MtpDevice::list_devices().map_or(true, |devices| {
            devices
                .iter()
                .any(|device| device.location_id == self.location)
        })
    }
}

fn read_part(
    storage: &Storage,
    handle: ObjectHandle,
    offset: u64,
    length: u64,
) -> std::result::Result<Vec<u8>, MtpError> {
    let mut part = Vec::new();
    while let Some(missing) = length.checked_sub(size(&part)).filter(|left| *left > 0) {
        let wanted = u32::try_from(missing).unwrap_or(u32::MAX);
        let start = offset + size(&part);
        let bytes = block_on(storage.read_range(handle, start, wanted))?;
        if bytes.is_empty() || size(&bytes) > missing {
            return Err(MtpError::NotFound);
        }
        part.extend(bytes);
    }
    Ok(part)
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
        MtpError::DeviceReset | MtpError::Timeout | MtpError::Io { .. } => Error::Unresponsive,
        MtpError::StaleHandle | MtpError::NotFound => Error::Changed,
        other => Error::unreadable(&other),
    }
}
