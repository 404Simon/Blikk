use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use blikk_core::import::{BadFolder, Device, Import, Shot, Source};
use blikk_core::item::{
    Album, Drive, Inspection, ItemId, Library, LibraryId, Place, Presence, Progress, Thumbnail,
};
use blikk_core::paths::Paths;
use blikk_core::problem::Problem;
use blikk_core::protocol::{Event, Frame, Opened, Request, Response, Snapshot};
use blikk_core::timeline::{Change, Timeline};
use blikk_import::phone::Connected;
use blikk_import::process::{Address, Failure};
use blikk_library::class::Class;
use blikk_library::reconcile::{Known, Plan};
use blikk_library::scope::Scopes;
use blikk_library::store::{self, Files, Job, Store, StoredLibrary, Unfinished, version};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};

use crate::cache;
use crate::drives::{self, Drives, Filesystem};
use crate::imports::Session;
use crate::keeper::{self, Signal};
use crate::launcher::Launcher;
use crate::phones::System;
use crate::pool::Pool;
use crate::volumes;
use crate::worker::{Outcome, Task};

const QUEUED_FRAMES: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{}: a plug-in for this video is not installed", .0.display())]
    MissingCodec(PathBuf),
    #[error(transparent)]
    Store(#[from] store::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("the folder is already part of the library \"{0}\"")]
    Overlaps(String),
    #[error("Blikk keeps its own files in this folder")]
    OwnFolder,
    #[error("the name is empty")]
    NoName,
    #[error("the photo is gone")]
    Gone,
    #[error("the device is not connected")]
    Disconnected,
    #[error("the drive of the photo is not connected")]
    Offline,
    #[error("the library is not connected")]
    LibraryOffline,
    #[error("the folder of the library is empty")]
    LibraryEmpty,
    #[error("the import from {0} is not finished")]
    Importing(String),
    #[error("there is no open import")]
    NoImport,
    #[error("the library has no space for this, {0} bytes are missing")]
    Full(u64),
    #[error("the computer has no space for this, {0} bytes are missing")]
    ComputerFull(u64),
    #[error(transparent)]
    BadFolder(#[from] BadFolder),
    #[error(transparent)]
    Drive(#[from] drives::Error),
    #[error(transparent)]
    Device(#[from] Failure),
    #[error("{0}")]
    Unreadable(String),
}

impl Error {
    pub(crate) fn problem(&self) -> Problem {
        match self {
            Self::Store(_) => Problem::Unexpected,
            Self::Io(_) | Self::Unreadable(_) => Problem::Unreadable,
            Self::Overlaps(library) => Problem::FolderInLibrary {
                library: library.clone(),
            },
            Self::MissingCodec(_) => Problem::MissingCodec,
            Self::OwnFolder => Problem::OwnFolder,
            Self::NoName => Problem::NoName,
            Self::Gone => Problem::PhotoGone,
            Self::Disconnected
            | Self::Drive(drives::Error::Gone)
            | Self::Device(Failure::Disconnected) => Problem::Disconnected,
            Self::Offline => Problem::PhotoOffline,
            Self::LibraryOffline => Problem::LibraryOffline,
            Self::LibraryEmpty => Problem::LibraryEmpty,
            Self::Importing(device) => Problem::Importing {
                device: device.clone(),
            },
            Self::NoImport | Self::Device(Failure::Cancelled) => Problem::NoImport,
            Self::Full(bytes) => Problem::MissingSpace { bytes: *bytes },
            Self::ComputerFull(bytes) => Problem::ComputerFull { bytes: *bytes },
            Self::BadFolder(folder) => (*folder).into(),
            Self::Drive(drives::Error::Bus(_)) => Problem::DriveClosed,
            Self::Device(Failure::Broken(fault) | Failure::Skipped(fault)) => fault.problem.clone(),
        }
    }
}

pub(crate) struct Hub {
    pub(crate) paths: Paths,
    pub(crate) pool: Pool,
    pub(crate) drives: Option<Drives>,
    pub(crate) launcher: Launcher,
    state: Mutex<State>,
    producing: Mutex<HashSet<PathBuf>>,
    produced: Condvar,
}

pub(crate) struct State {
    pub(crate) store: Store,
    timeline: Timeline,
    pub(crate) libraries: Vec<Library>,
    albums: Vec<Album>,
    removable: Vec<Drive>,
    phones: BTreeMap<System, Vec<Connected>>,
    new_drives: Vec<Drive>,
    pub(crate) sources: Vec<Source>,
    pub(crate) session: Option<Arc<Session>>,
    pub(crate) import: Option<Import>,
    pub(crate) shots: Vec<Shot>,
    pub(crate) importing: Option<JoinHandle<()>>,
    pub(crate) guests: usize,
    keepers: HashMap<LibraryId, Sender<Signal>>,
    listeners: HashMap<u64, Sender<Arc<Frame>>>,
    listened: u64,
}

impl Hub {
    pub(crate) fn open(
        paths: Paths,
        pool: Pool,
        drives: Option<Drives>,
        launcher: Launcher,
    ) -> Result<Self, Error> {
        let mut store = Store::open(&paths.index())?;
        store.retry_missing_codecs()?;
        let state = State {
            timeline: Timeline::new(store.items()?),
            libraries: store.libraries()?.into_iter().map(library).collect(),
            albums: store.albums()?,
            removable: Vec::new(),
            phones: BTreeMap::new(),
            new_drives: Vec::new(),
            sources: Vec::new(),
            session: None,
            import: None,
            shots: Vec::new(),
            importing: None,
            guests: 0,
            keepers: HashMap::new(),
            listeners: HashMap::new(),
            listened: 0,
            store,
        };
        Ok(Self {
            paths,
            pool,
            drives,
            launcher,
            state: Mutex::new(state),
            producing: Mutex::default(),
            produced: Condvar::new(),
        })
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn producing(&self) -> MutexGuard<'_, HashSet<PathBuf>> {
        self.producing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn keep_libraries(hub: &Arc<Self>) -> Result<(), Error> {
        let libraries = hub.state().store.libraries()?;
        for library in libraries {
            tracing::info!("library {} is {}", library.id.0, library.name);
            Self::keep(hub, library);
        }
        Ok(())
    }

    fn keep(hub: &Arc<Self>, library: StoredLibrary) {
        let id = library.id;
        let signals = keeper::start(Arc::clone(hub), library);
        hub.state().keepers.insert(id, signals);
    }

    pub(crate) fn mounts_changed(&self) {
        for keeper in self.state().keepers.values() {
            drop(keeper.send(Signal::MountsChanged));
        }
    }

    pub(crate) fn known_volumes(&self) -> HashSet<String> {
        self.state().known_volumes()
    }

    pub(crate) fn set_drives(&self, present: &[Filesystem]) -> Result<(), Error> {
        let mut state = self.state();
        state.removable = present
            .iter()
            .filter(|filesystem| filesystem.is_removable)
            .map(|filesystem| Drive {
                volume: filesystem.volume.clone(),
                name: filesystem.name.clone(),
            })
            .collect();
        state.refresh_sources();
        state.refresh_drives()
    }

    pub(crate) fn set_phones(&self, system: System, phones: &[Connected]) {
        let mut state = self.state();
        state.phones.insert(system, phones.to_vec());
        state.refresh_sources();
    }

    fn ignore_drive(&self, volume: &str) -> Result<(), Error> {
        let mut state = self.state();
        state.store.ignore_drive(volume)?;
        state.refresh_drives()
    }

    pub(crate) fn listen(hub: &Arc<Self>) -> Listening {
        let (listener, frames) = bounded(QUEUED_FRAMES);
        let mut state = hub.state();
        let snapshot = Snapshot {
            libraries: state.libraries.clone(),
            new_drives: state.new_drives.clone(),
            albums: state.albums.clone(),
            items: state.timeline.items().to_vec(),
            sources: state.sources.clone(),
            import: state.import.clone(),
            shots: state.shots.clone(),
        };
        drop(listener.send(Arc::new(Frame::Event(Event::Snapshot(Box::new(snapshot))))));
        let id = state.listened;
        state.listened += 1;
        state.listeners.insert(id, listener);
        drop(state);
        Listening {
            hub: Arc::clone(hub),
            id,
            frames,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn answer(hub: &Arc<Self>, request: Request) -> Result<Response, Error> {
        match request {
            Request::AddLibrary { name, folder } => {
                return Self::add_library(hub, &name, &folder).map(Response::LibraryAdded);
            }
            Request::RenameLibrary { library, name } => {
                let name = named(&name)?;
                hub.state().store.rename_library(library, &name)?;
                hub.change_library(library, |library| library.name = name);
            }
            Request::ForgetLibrary(library) => hub.forget_library(library)?,
            Request::OpenDrive { volume } => {
                let drives = hub.drives.as_ref().ok_or(drives::Error::Gone)?;
                return Ok(Response::DriveOpened(drives.open(&volume)?));
            }
            Request::IgnoreDrive { volume } => hub.ignore_drive(&volume)?,
            Request::CreateAlbum { name, items } => {
                let name = named(&name)?;
                let album = hub.change_albums(|store| store.create_album(&name, &items))?;
                return Ok(Response::AlbumCreated(album));
            }
            Request::RenameAlbum { album, name } => {
                let name = named(&name)?;
                hub.change_albums(|store| store.rename_album(album, &name))?;
            }
            Request::DeleteAlbum(album) => {
                hub.change_albums(|store| store.delete_album(album))?;
                tracing::info!("album {} is deleted", album.0);
            }
            Request::AddToAlbum { album, items } => {
                hub.change_albums(|store| store.add_to_album(album, &items))?;
            }
            Request::RemoveFromAlbum { album, items } => {
                hub.change_albums(|store| store.remove_from_album(album, &items))?;
            }
            Request::Open(item) => return hub.open_item(item).map(Response::Opened),
            Request::Browse { library, folder } => {
                return Ok(Response::Browsed(
                    hub.state().store.browse(library, &folder)?,
                ));
            }
            Request::FindFolder(item) => {
                let files = hub.state().store.files(item)?.ok_or(Error::Gone)?;
                let folder = files.path.parent().unwrap_or_else(|| Path::new(""));
                return Ok(Response::FolderFound(folder.to_owned()));
            }
            Request::Locate(library) => return hub.locate(library).map(Response::Located),
            Request::ChooseFolder { library, folder } => {
                let root = hub.locate(library)?.canonicalize()?;
                let folder = folder.canonicalize()?;
                let inside = folder
                    .strip_prefix(root)
                    .map_err(|_elsewhere| BadFolder::Outside)?;
                return Ok(Response::FolderChosen(inside.to_owned().try_into()?));
            }
            Request::OpenImport { device, library } => Self::open_import(hub, device, library)?,
            Request::LeaveImport => hub.state().leave_import(),
            Request::Folders(parent) => return hub.folders(parent).map(Response::Folders),
            Request::Scan(scanned) => hub.scan(scanned)?,
            Request::Preview(shot) => return hub.preview(shot).map(Response::Previewed),
            Request::OpenShot(shot) => return hub.open_shot(shot),
            Request::Copy(copy) => hub.copy(copy)?,
            Request::ContinueCopying => hub.continue_copying()?,
            Request::StopCopying => hub.stop_copying()?,
        }
        Ok(Response::Done)
    }

    pub(crate) fn locate(&self, library: LibraryId) -> Result<PathBuf, Error> {
        let libraries = self.state().libraries.clone();
        let library = libraries.iter().find(|known| known.id == library);
        library
            .and_then(|library| volumes::resolve(&library.place))
            .ok_or(Error::LibraryOffline)
    }

    fn add_library(hub: &Arc<Self>, name: &str, folder: &Path) -> Result<LibraryId, Error> {
        let name = named(name)?;
        let folder = folder.canonicalize()?;
        let Paths {
            data,
            cache,
            state,
            runtime,
        } = &hub.paths;
        for own in [data, cache, state, runtime] {
            if folder.starts_with(own.canonicalize()?) {
                return Err(Error::OwnFolder);
            }
        }
        let place = volumes::place_of(&folder)?;
        let stored = {
            let mut state = hub.state();
            if let Some(other) = state
                .libraries
                .iter()
                .find(|library| overlaps(&library.place, &place))
            {
                return Err(Error::Overlaps(other.name.clone()));
            }
            let id = state.store.add_library(&name, &place)?;
            tracing::info!(
                "library {} is {name}, added from {}",
                id.0,
                folder.display()
            );
            let stored = StoredLibrary { id, name, place };
            state.libraries.push(library(stored.clone()));
            state.tell_libraries();
            state.refresh_drives()?;
            stored
        };
        let id = stored.id;
        Self::keep(hub, stored);
        Ok(id)
    }

    fn forget_library(&self, library: LibraryId) -> Result<(), Error> {
        let mut state = self.state();
        let change = state.store.forget_library(library)?;
        tracing::info!("library {} is forgotten", library.0);
        let import = state.drop_import(library);
        if let Some(keeper) = state.keepers.remove(&library) {
            drop(keeper.send(Signal::Stop));
        }
        state.libraries.retain(|known| known.id != library);
        state.tell_libraries();
        state.refresh_drives()?;
        state.show(change)?;
        drop(state);
        if let Some(import) = import {
            import.stop(Duration::ZERO);
        }
        Ok(())
    }

    pub(crate) fn set_presence(&self, library: LibraryId, presence: Presence) {
        self.change_library(library, |library| {
            if library.presence != presence {
                tracing::info!("{} is {presence:?}", library.name);
            }
            library.presence = presence;
        });
    }

    pub(crate) fn set_progress(&self, library: LibraryId, progress: Option<Progress>) {
        self.change_library(library, |library| library.progress = progress);
    }

    fn change_library(&self, id: LibraryId, change: impl FnOnce(&mut Library)) {
        let mut state = self.state();
        let Some(library) = state.libraries.iter_mut().find(|library| library.id == id) else {
            return;
        };
        let before = library.clone();
        change(library);
        if *library != before {
            state.tell_libraries();
        }
    }

    fn change_albums<T>(
        &self,
        change: impl FnOnce(&mut Store) -> store::Result<T>,
    ) -> Result<T, Error> {
        let mut state = self.state();
        let result = change(&mut state.store)?;
        state.refresh_albums()?;
        Ok(result)
    }

    pub(crate) fn known(&self, library: LibraryId, scopes: &Scopes) -> Result<Vec<Known>, Error> {
        Ok(self.state().store.known(library, scopes)?)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn apply(&self, library: LibraryId, plan: &Plan) -> Result<(), Error> {
        self.change_items(|store| store.apply(library, plan))?;
        if !plan.moved.is_empty() {
            self.state().tell(Event::Moved(library));
        }
        Ok(())
    }

    pub(crate) fn inspected(&self, results: &[(Job, Inspection)]) -> Result<(), Error> {
        self.change_items(|store| store.inspected(results))
    }

    pub(crate) fn drawn(&self, results: &[(Job, Thumbnail)]) -> Result<(), Error> {
        self.change_items(|store| store.drawn(results))
    }

    pub(crate) fn versions(&self) -> Result<HashMap<ItemId, u32>, Error> {
        Ok(self.state().store.versions()?)
    }

    pub(crate) fn redraw_lost(&self, library: LibraryId) -> Result<(), Error> {
        let mut thumbnails = self.state().store.thumbnails(library)?;
        thumbnails.retain(|(id, version)| !self.paths.thumbnail(*id, *version).exists());
        if thumbnails.is_empty() {
            return Ok(());
        }
        tracing::info!("drawing {} lost thumbnails again", thumbnails.len());
        let lost: Vec<_> = thumbnails.into_iter().map(|(id, _)| id).collect();
        self.change_items(|store| store.forget_thumbnails(&lost))
    }

    pub(crate) fn to_inspect(&self, library: LibraryId, limit: u32) -> Result<Vec<Job>, Error> {
        Ok(self.state().store.to_inspect(library, limit)?)
    }

    pub(crate) fn to_draw(&self, library: LibraryId, limit: u32) -> Result<Vec<Job>, Error> {
        Ok(self.state().store.to_draw(library, limit)?)
    }

    pub(crate) fn unfinished(&self, library: LibraryId) -> Result<Unfinished, Error> {
        Ok(self.state().store.unfinished(library)?)
    }

    fn change_items(
        &self,
        change: impl FnOnce(&mut Store) -> store::Result<Change>,
    ) -> Result<(), Error> {
        let mut state = self.state();
        let change = change(&mut state.store)?;
        state.show(change)
    }

    fn open_item(&self, id: ItemId) -> Result<Opened, Error> {
        let (files, place) = {
            let state = self.state();
            let files = state.store.files(id)?.ok_or(Error::Gone)?;
            let library = state
                .libraries
                .iter()
                .find(|library| library.id == files.library)
                .ok_or(Error::Gone)?;
            (files, library.place.clone())
        };
        let root = volumes::resolve(&place).ok_or(Error::Offline)?;
        let file = root.join(&files.path);
        if !file.exists() {
            return Err(Error::Gone);
        }
        Ok(Opened {
            display: self.display(id, &files, &file)?,
            motion: self.motion(id, &files, &root, &file)?,
            bytes: files.stamp.bytes,
            file,
        })
    }

    fn display(&self, id: ItemId, files: &Files, file: &Path) -> Result<PathBuf, Error> {
        if is_shown_directly(file)? {
            return Ok(file.to_owned());
        }
        let target = self.cached(cache::DISPLAY, id, files, "jpg");
        self.produce(target, |target| {
            let file = file.to_owned();
            self.perform(Task::Convert { file, target })
        })
    }

    fn motion(
        &self,
        id: ItemId,
        files: &Files,
        root: &Path,
        file: &Path,
    ) -> Result<Option<PathBuf>, Error> {
        if let Some(clip) = &files.clip {
            return Ok(Some(root.join(clip)));
        }
        let Some(start) = files.motion else {
            return Ok(None);
        };
        let target = self.cached(cache::MOTION, id, files, "mp4");
        self.produce(target, |target| {
            self.perform(Task::ExtractMotion {
                file: file.to_owned(),
                start,
                target,
            })
        })
        .map(Some)
    }

    fn cached(&self, folder: &str, id: ItemId, files: &Files, extension: &str) -> PathBuf {
        let name = cache::name(id, version(&files.stamp));
        self.paths
            .cache
            .join(format!("{folder}/{name}.{extension}"))
    }

    pub(crate) fn produce(
        &self,
        target: PathBuf,
        make: impl FnOnce(PathBuf) -> Result<(), Error>,
    ) -> Result<PathBuf, Error> {
        let producing = self.producing();
        let mut producing = self
            .produced
            .wait_while(producing, |producing| producing.contains(&target))
            .unwrap_or_else(PoisonError::into_inner);
        if target.exists() {
            return Ok(target);
        }
        producing.insert(target.clone());
        drop(producing);
        let result = make(target.clone());
        self.producing().remove(&target);
        self.produced.notify_all();
        result.map(|()| target)
    }

    pub(crate) fn perform(&self, task: Task) -> Result<(), Error> {
        let file = task.file().to_owned();
        match self.pool.run(task) {
            Outcome::Written | Outcome::Inspected(_) => Ok(()),
            Outcome::MissingCodec => Err(Error::MissingCodec(file)),
            Outcome::Failed(reason) => {
                Err(Error::Unreadable(format!("{}: {reason}", file.display())))
            }
        }
    }
}

pub(crate) fn is_shown_directly(file: &Path) -> io::Result<bool> {
    Ok(Class::of(file) == Some(Class::Video) || blikk_media::is_shown_directly(file)?)
}

pub(crate) struct Listening {
    hub: Arc<Hub>,
    id: u64,
    pub(crate) frames: Receiver<Arc<Frame>>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.hub.state().listeners.remove(&self.id);
    }
}

impl State {
    pub(crate) fn tell(&mut self, event: Event) {
        let frame = Arc::new(Frame::Event(event));
        self.listeners
            .retain(|_, listener| match listener.try_send(Arc::clone(&frame)) {
                Ok(()) => true,
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
            });
    }

    fn tell_libraries(&mut self) {
        self.tell(Event::Libraries(self.libraries.clone()));
    }

    pub(crate) fn address_of(&self, phone: &Device) -> Option<Address> {
        let mut phones = self.phones.values().flatten();
        let phone = phones.find(|connected| connected.device == *phone)?;
        Some(phone.address.clone())
    }

    fn known_volumes(&self) -> HashSet<String> {
        self.libraries
            .iter()
            .filter_map(|library| match &library.place {
                Place::Drive { volume, .. } => Some(volume.clone()),
                Place::Folder(_) => None,
            })
            .collect()
    }

    fn refresh_sources(&mut self) {
        let phones = self.phones.values().flatten().map(|phone| Source {
            device: phone.device.clone(),
            name: phone.name.clone(),
        });
        let drives = self.removable.iter().map(|drive| Source {
            device: Device::Drive {
                volume: drive.volume.clone(),
            },
            name: drive.name.clone(),
        });
        let sources: Vec<_> = phones.chain(drives).collect();
        if sources != self.sources {
            let names: Vec<_> = sources.iter().map(|source| source.name.as_str()).collect();
            tracing::info!("connected devices: [{}]", names.join(", "));
            self.sources.clone_from(&sources);
            self.tell(Event::Sources(sources));
        }
        self.end_disconnected_import();
    }

    pub(crate) fn touch(&self, library: LibraryId, paths: Vec<PathBuf>) {
        if let Some(keeper) = self.keepers.get(&library) {
            drop(keeper.send(Signal::Touched(paths)));
        }
    }

    fn refresh_drives(&mut self) -> Result<(), Error> {
        let known = self.known_volumes();
        let ignored = self.store.ignored_drives()?;
        let mut drives = self.removable.clone();
        drives.retain(|drive| !known.contains(&drive.volume) && !ignored.contains(&drive.volume));
        if drives != self.new_drives {
            self.new_drives.clone_from(&drives);
            self.tell(Event::NewDrives(drives));
        }
        Ok(())
    }

    pub(crate) fn show(&mut self, change: Change) -> Result<(), Error> {
        if change.is_empty() {
            return Ok(());
        }
        self.timeline.apply(change.clone());
        self.tell(Event::Items(change));
        self.refresh_albums()
    }

    pub(crate) fn refresh_albums(&mut self) -> Result<(), Error> {
        let albums = self.store.albums()?;
        if albums != self.albums {
            self.albums.clone_from(&albums);
            self.tell(Event::Albums(albums));
        }
        Ok(())
    }
}

fn library(stored: StoredLibrary) -> Library {
    Library {
        id: stored.id,
        name: stored.name,
        place: stored.place,
        presence: Presence::Offline,
        progress: None,
    }
}

pub(crate) fn named(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::NoName);
    }
    Ok(name.to_owned())
}

fn overlaps(one: &Place, other: &Place) -> bool {
    let (one, other) = match (one, other) {
        (Place::Folder(one), Place::Folder(other)) => (one, other),
        (
            Place::Drive { volume, folder },
            Place::Drive {
                volume: other_volume,
                folder: other_folder,
            },
        ) if volume == other_volume => (folder, other_folder),
        _ => return false,
    };
    one.starts_with(other) || other.starts_with(one)
}
