use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::item::{AlbumId, LibraryId, LocalTime};
use crate::problem::Problem;
use crate::scanned::Scanned;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Device {
    Drive { volume: String },
    Android { id: String },
    Iphone { udid: String },
}

impl Display for Device {
    fn fmt(&self, formatter: &mut Formatter) -> fmt::Result {
        match self {
            Self::Drive { volume } => write!(formatter, "drive:{volume}"),
            Self::Android { id } => write!(formatter, "android:{id}"),
            Self::Iphone { udid } => write!(formatter, "iphone:{udid}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub device: Device,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ShotId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShotKind {
    Photo,
    Live,
    Video,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShotState {
    New,
    Known,
    Waiting,
    Copied,
    Failed(Problem),
}

impl ShotState {
    pub const fn can_be_copied(&self) -> bool {
        matches!(self, Self::New | Self::Failed(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shot {
    pub id: ShotId,
    pub kind: ShotKind,
    pub taken: LocalTime,
    pub bytes: u64,
    pub state: ShotState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    Connecting,
    Locked,
    Silent,
    Listing { found: u64 },
    Comparing { done: u64, total: u64 },
    Ready,
    Closed,
    Failed(Problem),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copying {
    pub done: u64,
    pub total: u64,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Import {
    pub source: Source,
    pub library: LibraryId,
    pub scanned: Scanned,
    pub stage: Stage,
    pub copying: Option<Copying>,
    pub copied: u64,
    pub failed: u64,
    pub left_over: u64,
    pub left_out: LeftOut,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    pub kinds: BTreeMap<String, u64>,
    pub only_in_icloud: u64,
    #[serde(with = "crate::raw")]
    pub unreadable: Vec<PathBuf>,
}

impl LeftOut {
    pub const fn may_miss_photos(&self) -> bool {
        self.only_in_icloud > 0 || !self.unreadable.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlbumChoice {
    Existing(AlbumId),
    New(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Unchecked", into = "Unchecked")]
pub struct Folder(PathBuf);

#[derive(Serialize, Deserialize)]
struct Unchecked(#[serde(with = "crate::raw")] PathBuf);

impl TryFrom<Unchecked> for Folder {
    type Error = BadFolder;

    fn try_from(Unchecked(path): Unchecked) -> Result<Self, BadFolder> {
        path.try_into()
    }
}

impl From<Folder> for Unchecked {
    fn from(Folder(path): Folder) -> Self {
        Self(path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BadFolder {
    #[error("the folder is not in the library")]
    Outside,
    #[error("the folder is hidden")]
    Hidden,
}

impl From<BadFolder> for Problem {
    fn from(folder: BadFolder) -> Self {
        match folder {
            BadFolder::Outside => Self::FolderOutside,
            BadFolder::Hidden => Self::FolderHidden,
        }
    }
}

impl Folder {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl TryFrom<PathBuf> for Folder {
    type Error = BadFolder;

    fn try_from(path: PathBuf) -> Result<Self, BadFolder> {
        for part in path.components() {
            match part {
                Component::Normal(name) if name.as_encoded_bytes().starts_with(b".") => {
                    return Err(BadFolder::Hidden);
                }
                Component::Normal(_) => {}
                Component::Prefix(_)
                | Component::RootDir
                | Component::CurDir
                | Component::ParentDir => return Err(BadFolder::Outside),
            }
        }
        Ok(Self(path))
    }
}

impl From<Folder> for PathBuf {
    fn from(folder: Folder) -> Self {
        folder.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_stays_inside_the_library_and_is_never_hidden() {
        for good in ["", "Trips", "Trips/Norway 2024"] {
            assert_eq!(
                Folder::try_from(PathBuf::from(good)).unwrap().path(),
                Path::new(good)
            );
        }
        for bad in ["/tmp", "..", "a/../b", ".hidden", "a/.b"] {
            assert!(Folder::try_from(PathBuf::from(bad)).is_err(), "{bad}");
        }
    }
}
