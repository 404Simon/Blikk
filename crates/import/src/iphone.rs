mod channel;
mod files;
mod lockdown;
pub(crate) mod message;
pub(crate) mod muxer;
mod record;
#[cfg(test)]
mod tests;
mod watch;

use std::io;
use std::path::{Path, PathBuf};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::scanned::Scanned;
use blikk_library::class::{Class, kind};
use blikk_library::scan::is_hidden;
use plist::Dictionary;

use crate::excerpt::{Excerpt, FIRST_SECONDS};
use crate::phone::is_name;
use crate::source::{
    Error, Extent, Listing, Moment, Obstacle, Result, Source, SourceFile, size, whole,
};

use files::{Files, Kind, Opened};
use lockdown::{Lockdown, Refusal};
use muxer::Muxer;
use record::Record;

pub use watch::watch;

const DAMAGED_PAIRING: &str = "the pairing of this computer with the phone is damaged";
const SERVICE: &str = "com.apple.afc";
const PHOTOS: [&str; 2] = ["DCIM", "PhotoData/CPLAssets"];
const THUMBNAILS: [&str; 2] = [
    "PhotoData/Thumbnails/V2",
    "PhotoData/Thumbnails/VideoKeyFrames",
];

pub struct Iphone {
    muxer: Muxer,
    udid: String,
    device: u32,
    record: Option<Dictionary>,
    has_paired: bool,
    files: Option<Files>,
}

impl Iphone {
    pub fn open(udid: String, device: u32) -> Result<Self> {
        let muxer = Muxer::find().map_err(|error| explain(&error))?;
        Ok(Self::at(muxer, udid, device))
    }

    const fn at(muxer: Muxer, udid: String, device: u32) -> Self {
        Self {
            muxer,
            udid,
            device,
            record: None,
            has_paired: false,
            files: None,
        }
    }

    fn connect(&self) -> std::result::Result<Files, Refusal> {
        let record = self.muxer.record(&self.udid)?;
        let record = record.ok_or(Refusal::NotPaired)?;
        let record: Record = plist::from_bytes(&record)
            .map_err(|_damaged| Refusal::Other(DAMAGED_PAIRING.to_owned()))?;
        let lockdown = Lockdown::connect(&self.muxer, self.device)?;
        let mut session = lockdown.start_session(&record)?;
        let channel = session.open_service(SERVICE, (&self.muxer, self.device), &record)?;
        Ok(Files::new(channel))
    }

    fn pair(&mut self) -> std::result::Result<(), Refusal> {
        let mut lockdown = Lockdown::connect(&self.muxer, self.device)?;
        let mut record = match self.record.take() {
            Some(record) => record,
            None => lockdown.new_record(&self.muxer.buid()?)?,
        };
        let paired = lockdown.pair(&mut record);
        let record = self.record.insert(record);
        paired?;
        self.muxer.save(&self.udid, self.device, record)?;
        self.has_paired = true;
        Ok(())
    }

    fn files(&mut self) -> Result<&mut Files> {
        self.files.as_mut().ok_or(Error::Disconnected)
    }

    fn thumbnail(&mut self, shot: &Path) -> Result<SourceFile> {
        let files = self.files()?;
        for folder in THUMBNAILS.map(|folder| Path::new(folder).join(shot)) {
            let names = match files.list(&folder) {
                Err(Error::Changed) => continue,
                names => names?,
            };
            let mut thumbnails = Vec::new();
            for path in names.iter().map(|name| folder.join(name)) {
                let description = files.describe(&path)?;
                thumbnails.push(description.file(path));
            }
            if let Some(largest) = thumbnails.into_iter().max_by_key(|file| file.bytes) {
                return Ok(largest);
            }
        }
        Err(Error::Unreadable(
            "the phone has no preview of it".to_owned(),
        ))
    }

    fn with<T>(
        &mut self,
        file: &SourceFile,
        act: impl FnOnce(&mut Self, Opened) -> Result<T>,
    ) -> Result<T> {
        let opened = self.files()?.open(&file.path)?;
        let result = act(self, opened);
        if !matches!(&result, Err(error) if error.ends_the_import()) {
            self.files()?.close(opened)?;
        }
        result
    }
}

impl Source for Iphone {
    fn reach(&mut self) -> Result<Option<Obstacle>> {
        let connected = match self.connect() {
            Err(Refusal::NotPaired) if !self.has_paired => {
                self.pair().and_then(|()| self.connect())
            }
            connected => connected,
        };
        match connected {
            Ok(files) => {
                self.files = Some(files);
                Ok(None)
            }
            Err(Refusal::Locked | Refusal::Undecided) => Ok(Some(Obstacle::Locked)),
            Err(Refusal::NotPaired | Refusal::Denied) => Err(Error::Untrusted),
            Err(Refusal::Other(reason)) => Err(Error::Unreadable(reason)),
            Err(Refusal::Failed(error)) => Err(explain(&error)),
        }
    }

    fn folders(&mut self, _: &Path, _: &mut dyn FnMut(u64) -> Result<()>) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    fn list(
        &mut self,
        _: &Scanned,
        on_found: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Listing> {
        let files = self.files()?;
        let mut listing = Listing::default();
        let mut folders = PHOTOS.map(PathBuf::from).to_vec();
        while let Some(folder) = folders.pop() {
            let names = match files.list(&folder) {
                Ok(names) => names,
                Err(Error::Changed) if PHOTOS.iter().any(|root| folder == Path::new(root)) => {
                    continue;
                }
                Err(error) if error.ends_the_import() => return Err(error),
                Err(_unreadable) => {
                    listing.left_out.unreadable.push(folder);
                    continue;
                }
            };
            for name in names.iter().filter(|name| !is_hidden(name)) {
                on_found(size(&listing.files))?;
                let path = folder.join(name);
                if !is_name(name) {
                    listing.left_out.unreadable.push(path);
                    continue;
                }
                let description = match files.describe(&path) {
                    Ok(description) => description,
                    Err(error) if error.ends_the_import() => return Err(error),
                    Err(_unreadable) => {
                        listing.left_out.unreadable.push(path);
                        continue;
                    }
                };
                match description.kind {
                    Kind::Folder => folders.push(path),
                    Kind::File if Class::of(&path).is_some() && description.bytes == 0 => {
                        listing.left_out.only_in_icloud += 1;
                    }
                    Kind::File if Class::of(&path).is_some() => {
                        listing.files.push(description.file(path));
                    }
                    Kind::File => *listing.left_out.kinds.entry(kind(&path)).or_default() += 1,
                    Kind::Other => listing.left_out.unreadable.push(path),
                }
            }
        }
        Ok(listing)
    }

    fn read(
        &mut self,
        file: &SourceFile,
        on_moment: &mut dyn FnMut(Moment<'_>) -> Result<()>,
    ) -> Result<()> {
        self.with(file, |phone, opened| {
            loop {
                let bytes = phone.files()?.read(opened, u64::MAX)?;
                if bytes.is_empty() {
                    break;
                }
                on_moment(Moment::Bytes(&bytes))?;
                on_moment(Moment::Pause(phone))?;
            }
            let now = phone.files()?.describe(&file.path)?;
            if (now.bytes, now.modified) == (file.bytes, file.modified) {
                Ok(())
            } else {
                Err(Error::Changed)
            }
        })
    }

    fn fingerprint(&mut self, file: &SourceFile) -> Result<Fingerprint> {
        self.with(file, |phone, opened| {
            let files = phone.files()?;
            Fingerprint::of(file.bytes, |offset, length| {
                read_part(files, opened, offset, length)
            })
        })
    }

    fn preview(&mut self, file: &SourceFile, extent: Extent) -> Result<Excerpt> {
        let is_video = Class::of(&file.path) == Some(Class::Video);
        match extent {
            Extent::Beginning => {
                let thumbnail = self.thumbnail(&file.path)?;
                whole(self, &thumbnail)
            }
            Extent::Enough if is_video => self.with(file, |phone, opened| {
                let files = phone.files()?;
                Excerpt::of_video(file.bytes, FIRST_SECONDS, |offset, length| {
                    read_part(files, opened, offset, length)
                })
            }),
            Extent::Enough => whole(self, file),
            Extent::Part { at, length } => self.with(file, |phone, opened| {
                let content = read_part(phone.files()?, opened, at, length)?;
                Ok(Excerpt::part(file.bytes, at, content))
            }),
        }
    }
}

fn read_part(files: &mut Files, opened: Opened, offset: u64, length: u64) -> Result<Vec<u8>> {
    files.seek(opened, offset)?;
    let mut part = Vec::new();
    while let Some(missing) = length.checked_sub(size(&part)).filter(|left| *left > 0) {
        let bytes = files.read(opened, missing)?;
        if bytes.is_empty() {
            return Err(Error::Changed);
        }
        part.extend(bytes);
    }
    Ok(part)
}

fn explain(error: &io::Error) -> Error {
    let is_mute = matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::InvalidData
    );
    if is_mute {
        Error::Unresponsive
    } else {
        Error::Disconnected
    }
}
