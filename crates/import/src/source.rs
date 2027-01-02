use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::LeftOut;
use blikk_core::scanned::Scanned;
use serde::{Deserialize, Serialize};

use crate::excerpt::Excerpt;

const LARGEST_PREVIEW: u64 = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the import was cancelled")]
    Cancelled,
    #[error("the device was disconnected")]
    Disconnected,
    #[error("another program is using the device")]
    InUse,
    #[error("the computer does not let Blikk use the device")]
    Forbidden,
    #[error("the phone does not trust this computer")]
    Untrusted,
    #[error("the device stopped answering")]
    Unresponsive,
    #[error("could not read it: {0}")]
    Unreadable(String),
    #[error("it changed while it was copied")]
    Changed,
    #[error("the copy differs from the original")]
    Damaged,
    #[error("another program wrote a file with the same name")]
    Raced,
    #[error("the library is on this drive too")]
    Overlapping,
    #[error("another import into this library is running")]
    Busy,
    #[error("there is not enough space in the library")]
    Full,
    #[error("could not write to the library: {0}")]
    Unwritable(io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn unwritable(error: io::Error) -> Self {
        let is_full = matches!(
            error.kind(),
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
        );
        if is_full {
            Self::Full
        } else {
            Self::Unwritable(error)
        }
    }

    pub(crate) fn unreadable(error: &impl ToString) -> Self {
        Self::Unreadable(error.to_string())
    }

    pub(crate) fn ends_the_import(&self) -> bool {
        match self {
            Self::Disconnected
            | Self::InUse
            | Self::Forbidden
            | Self::Untrusted
            | Self::Unresponsive
            | Self::Overlapping
            | Self::Busy
            | Self::Full => true,
            Self::Unwritable(error) => !matches!(
                error.kind(),
                io::ErrorKind::InvalidInput
                    | io::ErrorKind::FileTooLarge
                    | io::ErrorKind::InvalidFilename
                    | io::ErrorKind::NotADirectory
            ),
            Self::Cancelled | Self::Unreadable(_) | Self::Changed | Self::Damaged | Self::Raced => {
                false
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SourceFile {
    #[serde(with = "blikk_core::raw")]
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<i64>,
}

impl SourceFile {
    pub fn time(&self) -> Option<SystemTime> {
        let modified = self.modified?;
        let distance = Duration::from_nanos(modified.unsigned_abs());
        if modified < 0 {
            SystemTime::UNIX_EPOCH.checked_sub(distance)
        } else {
            SystemTime::UNIX_EPOCH.checked_add(distance)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub files: Vec<SourceFile>,
    pub left_out: LeftOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Obstacle {
    Locked,
    Silent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Extent {
    Beginning,
    Enough,
    Part { at: u64, length: u64 },
}

pub enum Moment<'a> {
    Bytes(&'a [u8]),
    Pause(&'a mut dyn Source),
}

pub trait Source {
    fn reach(&mut self) -> Result<Option<Obstacle>>;
    fn list(
        &mut self,
        scanned: &Scanned,
        on_found: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Listing>;
    fn folders(
        &mut self,
        parent: &Path,
        on_found: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Vec<PathBuf>>;
    fn read(
        &mut self,
        file: &SourceFile,
        on_moment: &mut dyn FnMut(Moment<'_>) -> Result<()>,
    ) -> Result<()>;
    fn fingerprint(&mut self, file: &SourceFile) -> Result<Fingerprint>;
    fn preview(&mut self, file: &SourceFile, extent: Extent) -> Result<Excerpt>;
    fn is_connected(&self) -> bool {
        true
    }
}

pub(crate) fn size<T>(items: &[T]) -> u64 {
    u64::try_from(items.len()).unwrap_or(u64::MAX)
}

pub(crate) fn whole(source: &mut dyn Source, file: &SourceFile) -> Result<Excerpt> {
    if file.bytes > LARGEST_PREVIEW {
        return Err(Error::Unreadable(
            "it is too large for a preview".to_owned(),
        ));
    }
    let mut content = Vec::new();
    source.read(file, &mut |moment| {
        if let Moment::Bytes(bytes) = moment {
            content.extend(bytes);
        }
        Ok(())
    })?;
    Ok(Excerpt::whole(content))
}
