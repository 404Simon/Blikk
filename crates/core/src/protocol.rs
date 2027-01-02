use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::import::{AlbumChoice, Device, Folder, Import, Shot, ShotId, ShotState, Source};
use crate::item::{Album, AlbumId, Contents, Drive, Item, ItemId, Library, LibraryId, Size};
use crate::problem::Problem;
use crate::scanned::Scanned;
use crate::timeline::Change;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub id: u64,
    pub request: Request,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    AddLibrary {
        name: String,
        #[serde(with = "crate::raw")]
        folder: PathBuf,
    },
    RenameLibrary {
        library: LibraryId,
        name: String,
    },
    ForgetLibrary(LibraryId),
    OpenDrive {
        volume: String,
    },
    IgnoreDrive {
        volume: String,
    },
    CreateAlbum {
        name: String,
        items: Vec<ItemId>,
    },
    RenameAlbum {
        album: AlbumId,
        name: String,
    },
    DeleteAlbum(AlbumId),
    AddToAlbum {
        album: AlbumId,
        items: Vec<ItemId>,
    },
    RemoveFromAlbum {
        album: AlbumId,
        items: Vec<ItemId>,
    },
    Open(ItemId),
    Browse {
        library: LibraryId,
        #[serde(with = "crate::raw")]
        folder: PathBuf,
    },
    FindFolder(ItemId),
    Locate(LibraryId),
    ChooseFolder {
        library: LibraryId,
        #[serde(with = "crate::raw")]
        folder: PathBuf,
    },
    OpenImport {
        device: Device,
        library: LibraryId,
    },
    LeaveImport,
    Folders(#[serde(with = "crate::raw")] PathBuf),
    Scan(Scanned),
    Preview(ShotId),
    OpenShot(ShotId),
    Copy(Copy),
    ContinueCopying,
    StopCopying,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    pub shots: Vec<ShotId>,
    pub folder: Option<Folder>,
    pub album: Option<AlbumChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Done,
    LibraryAdded(LibraryId),
    DriveOpened(#[serde(with = "crate::raw")] PathBuf),
    AlbumCreated(AlbumId),
    Opened(Opened),
    Browsed(Contents),
    FolderFound(#[serde(with = "crate::raw")] PathBuf),
    Located(#[serde(with = "crate::raw")] PathBuf),
    FolderChosen(Folder),
    Folders(#[serde(with = "crate::raw")] Vec<PathBuf>),
    Previewed(#[serde(with = "crate::raw")] PathBuf),
    Arriving { done: u64, total: u64 },
    ShotOpened { opened: Opened, size: Option<Size> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    #[serde(with = "crate::raw")]
    pub file: PathBuf,
    #[serde(with = "crate::raw")]
    pub display: PathBuf,
    #[serde(with = "crate::raw")]
    pub motion: Option<PathBuf>,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub libraries: Vec<Library>,
    pub new_drives: Vec<Drive>,
    pub albums: Vec<Album>,
    pub items: Vec<Item>,
    pub sources: Vec<Source>,
    pub import: Option<Import>,
    pub shots: Vec<Shot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    Snapshot(Box<Snapshot>),
    Libraries(Vec<Library>),
    NewDrives(Vec<Drive>),
    Albums(Vec<Album>),
    Items(Change),
    Moved(LibraryId),
    Sources(Vec<Source>),
    Import(Option<Import>),
    Shots(Vec<Shot>),
    ShotStates(Vec<(ShotId, ShotState)>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Frame {
    Event(Event),
    Reply {
        id: u64,
        answer: Result<Response, Problem>,
    },
}
