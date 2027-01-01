use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::item::{Album, AlbumId, Drive, Item, ItemId, Library, LibraryId};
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
    AddLibrary { name: String, folder: PathBuf },
    RenameLibrary { library: LibraryId, name: String },
    ForgetLibrary(LibraryId),
    OpenDrive { volume: String },
    IgnoreDrive { volume: String },
    CreateAlbum { name: String, items: Vec<ItemId> },
    RenameAlbum { album: AlbumId, name: String },
    DeleteAlbum(AlbumId),
    AddToAlbum { album: AlbumId, items: Vec<ItemId> },
    RemoveFromAlbum { album: AlbumId, items: Vec<ItemId> },
    Open(ItemId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Done,
    LibraryAdded(LibraryId),
    DriveOpened(PathBuf),
    AlbumCreated(AlbumId),
    Opened(Opened),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    pub file: PathBuf,
    pub display: PathBuf,
    pub motion: Option<PathBuf>,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub libraries: Vec<Library>,
    pub new_drives: Vec<Drive>,
    pub albums: Vec<Album>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    Snapshot(Snapshot),
    Libraries(Vec<Library>),
    NewDrives(Vec<Drive>),
    Albums(Vec<Album>),
    Items(Change),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Frame {
    Event(Event),
    Reply {
        id: u64,
        answer: Result<Response, String>,
    },
}
