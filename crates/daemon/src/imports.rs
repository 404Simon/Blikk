use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::{
    AlbumChoice, Copying, Device, Import, LeftOut, Shot, ShotId, ShotState, Source, Stage,
};
use blikk_core::item::{LibraryId, LocalTime};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Copy, Event};
use blikk_core::scanned::Scanned;
use blikk_import::excerpt::Excerpt;
use blikk_import::process::{self, Address, Failure, Fault, Opening, Previews, Remote};
use blikk_import::shelf::Placing;
use blikk_import::source::{Extent, Obstacle, SourceFile};
use blikk_library::imports::{self, Candidate, Copied, Queued};
use blikk_library::reconcile::Known;
use blikk_library::scan::scan;
use blikk_library::scope::Scopes;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use data_encoding::HEXLOWER;
use jiff::Timestamp;
use sha2::{Digest, Sha256};

use crate::cache;
use crate::drives;
use crate::hub::{Error, Hub, State, named};
use crate::keeper::is_empty;
use crate::launcher::helper;
use crate::openings::Openings;
use crate::shots::{Seen, Shots, original};
use crate::worker::{Outcome, Task};

const GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(5);
const COMPARED_AT_ONCE: usize = 64;

type Importer = Remote<BufReader<ChildStdout>, BufWriter<ChildStdin>>;

pub(crate) struct Session {
    import: imports::Import,
    source: Source,
    phone: Option<Address>,
    root: PathBuf,
    wakes: Sender<()>,
    stops: AtomicU64,
    is_watched: AtomicBool,
    listed: Mutex<Option<Arc<Listed>>>,
    importer: Mutex<Option<Child>>,
    previews: Mutex<Vec<WantedPreview>>,
    folders: Mutex<Vec<Wanted<PathBuf, Vec<PathBuf>>>>,
}

struct Wanted<Q, A> {
    what: Q,
    answer: Sender<Result<A, Failure>>,
}

impl<Q, A> Wanted<Q, A> {
    fn satisfy(self, find: impl FnOnce(Q) -> Result<A, Failure>) -> Result<(), End> {
        let found = find(self.what);
        let end = match &found {
            Ok(_) | Err(Failure::Skipped(_)) => Ok(()),
            Err(failure) => Err(failure.clone().into()),
        };
        drop(self.answer.send(found));
        end
    }
}

type WantedPreview = Wanted<(SourceFile, Extent), Excerpt>;

struct Meanwhile<'a> {
    session: &'a Session,
    asked: VecDeque<Sender<Result<Excerpt, Failure>>>,
}

impl Previews for Meanwhile<'_> {
    fn next(&mut self) -> Option<(SourceFile, Extent)> {
        let Wanted { what, answer } = self.session.next(&self.session.previews)?;
        self.asked.push_back(answer);
        Some(what)
    }

    fn show(&mut self, excerpt: Result<Excerpt, Failure>) {
        if let Some(answer) = self.asked.pop_front() {
            drop(answer.send(excerpt));
        }
    }
}

pub(crate) struct Listed {
    pub(crate) address: Address,
    pub(crate) shots: Shots,
    pub(crate) openings: Openings,
}

enum Step {
    List,
    Copy { queued: Queued, stops: u64 },
    Wait,
    Leave,
}

enum End {
    Left,
    Disconnected,
    Broken(Fault),
}

impl From<Failure> for End {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Cancelled => Self::Left,
            Failure::Disconnected => Self::Disconnected,
            Failure::Broken(fault) | Failure::Skipped(fault) => Self::Broken(fault),
        }
    }
}

impl From<Error> for End {
    fn from(error: Error) -> Self {
        Self::Broken(Fault {
            problem: error.problem(),
            detail: error.to_string(),
        })
    }
}

impl From<io::Error> for End {
    fn from(error: io::Error) -> Self {
        Error::from(error).into()
    }
}

impl From<drives::Error> for End {
    fn from(error: drives::Error) -> Self {
        Error::from(error).into()
    }
}

impl From<blikk_library::store::Error> for End {
    fn from(error: blikk_library::store::Error) -> Self {
        Error::from(error).into()
    }
}

impl Session {
    pub(crate) fn wake(&self) {
        if self.wakes.send(()).is_err() {
            tracing::debug!("the import from {} is over", self.source.name);
        }
    }

    fn close(&self) {
        self.stops.fetch_add(1, Ordering::Relaxed);
        self.is_watched.store(false, Ordering::Relaxed);
        self.wake();
    }

    fn importer(&self) -> MutexGuard<'_, Option<Child>> {
        lock(&self.importer)
    }

    pub(crate) fn stop(&self, grace: Duration) {
        let Some(mut importer) = self.importer().take() else {
            return;
        };
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline && matches!(importer.try_wait(), Ok(None)) {
            thread::sleep(POLL);
        }
        if let Err(error) = importer.kill().and_then(|()| importer.wait()) {
            tracing::warn!("could not stop the import: {error}");
        }
    }

    fn start(self: &Arc<Self>, hub: &Hub, address: Address) -> Result<Importer, End> {
        let mut importer = hub.launcher.start(helper(process::COMMAND))?;
        let missing = || End::from(Failure::unexpected("the import has no pipe"));
        let orders = BufWriter::new(importer.stdin.take().ok_or_else(missing)?);
        let reports = BufReader::new(importer.stdout.take().ok_or_else(missing)?);
        *self.importer() = Some(importer);
        if !hub.state().is_open(self) {
            return Err(End::Left);
        }
        let opening = Opening {
            address,
            library: self.root.clone(),
        };
        Ok(Remote::open(reports, orders, &opening)?)
    }

    fn run(self: &Arc<Self>, hub: &Hub, wakes: &Receiver<()>) {
        if let Err(end) = self.serve(hub, wakes) {
            hub.state().end_import(self, end);
        }
        lock(&self.previews).clear();
        lock(&self.folders).clear();
        self.stop(GRACE);
    }

    fn serve(self: &Arc<Self>, hub: &Hub, wakes: &Receiver<()>) -> Result<(), End> {
        let name = &self.source.name;
        let address = self.address(hub)?;
        let started = self.start(hub, address.clone());
        let mut importer = match self.unless_left() {
            ControlFlow::Continue(()) => started?,
            ControlFlow::Break(()) => return Err(End::Left),
        };
        let mut before = None;
        importer.reach(&mut |obstacle| {
            if before.replace(obstacle) != Some(obstacle) {
                tracing::info!("{name} is {obstacle:?}");
            }
            hub.change_import(self, |import| {
                import.stage = match obstacle {
                    Obstacle::Locked => Stage::Locked,
                    Obstacle::Silent => Stage::Silent,
                };
            });
            self.unless_left()
        })?;
        loop {
            if let Some(wanted) = self.next(&self.folders) {
                wanted.satisfy(|parent| importer.folders(parent, &mut |_| self.unless_left()))?;
                continue;
            }
            if let Some(wanted) = self.next(&self.previews) {
                wanted.satisfy(|(file, extent)| importer.preview(file, extent))?;
                continue;
            }
            match hub.next_step(self)? {
                Step::List => self.list(hub, address.clone(), &mut importer)?,
                Step::Copy { queued, stops } => self.copy(hub, &mut importer, &queued, stops)?,
                Step::Wait => wakes.recv().map_err(io::Error::other)?,
                Step::Leave => return Ok(()),
            }
        }
    }

    fn has_stopped(&self, stops: u64) -> bool {
        self.stops.load(Ordering::Relaxed) != stops
    }

    fn has(&self, file: &Known) -> bool {
        fs::symlink_metadata(self.root.join(&file.path))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.stamp.bytes)
    }

    fn listed(&self) -> Option<Arc<Listed>> {
        lock(&self.listed).clone()
    }

    fn unless_left(&self) -> ControlFlow<()> {
        unless(!self.is_watched.load(Ordering::Relaxed))
    }

    fn next<Q, A>(&self, wanted: &Mutex<Vec<Wanted<Q, A>>>) -> Option<Wanted<Q, A>> {
        let mut wanted = lock(wanted);
        if !self.is_watched.load(Ordering::Relaxed) {
            wanted.clear();
        }
        wanted.pop()
    }

    fn address(&self, hub: &Hub) -> Result<Address, End> {
        match &self.import.device {
            Device::Drive { volume } => {
                let drives = hub.drives.as_ref().ok_or(drives::Error::Gone)?;
                Ok(Address::Drive(drives.open(volume)?))
            }
            Device::Android { .. } | Device::Iphone { .. } => {
                Ok(self.phone.clone().ok_or(End::Disconnected)?)
            }
        }
    }

    fn is_still_at(&self, hub: &Hub, address: &Address) -> bool {
        let now = match &self.import.device {
            Device::Drive { volume } => hub
                .drives
                .as_ref()
                .and_then(|drives| drives.folder_of(volume).ok()?)
                .map(Address::Drive),
            phone @ (Device::Android { .. } | Device::Iphone { .. }) => {
                hub.state().address_of(phone)
            }
        };
        now.as_ref() == Some(address)
    }

    fn list(
        self: &Arc<Self>,
        hub: &Hub,
        address: Address,
        importer: &mut Importer,
    ) -> Result<(), End> {
        let scanned = hub.state().scanned(&self.import.device)?;
        hub.change_import(self, |import| import.stage = Stage::Listing { found: 0 });
        let started = Instant::now();
        let listing = importer.list(scanned, &mut |found| {
            hub.change_import(self, |import| import.stage = Stage::Listing { found });
            self.unless_left()
        })?;
        let left_out = &listing.left_out;
        tracing::info!(
            "{} has {} photos and videos, listed in {} ms, left out {} other files, {} unreadable, {} only in iCloud",
            self.source.name,
            listing.files.len(),
            started.elapsed().as_millis(),
            left_out.kinds.values().sum::<u64>(),
            left_out.unreadable.len(),
            left_out.only_in_icloud
        );
        hub.change_import(self, |import| import.left_out = listing.left_out);
        let shots = Shots::group(listing.files);
        self.recognise(hub, &shots, importer)?;
        let listed = Arc::new(Listed {
            address,
            shots,
            openings: Openings::default(),
        });
        *lock(&self.listed) = Some(Arc::clone(&listed));
        Ok(hub.show_shots(self, &listed.shots)?)
    }

    fn recognise(
        self: &Arc<Self>,
        hub: &Hub,
        shots: &Shots,
        importer: &mut Importer,
    ) -> Result<(), End> {
        let before = hub.state().store.imported(&self.import)?;
        let mut candidates = hub.state().store.candidates(self.import.library)?;
        let is_there = |file: &Known| self.has(file);
        let suspects = shots.suspects(&Seen::new(&before, &is_there), &candidates);
        let total = u64::try_from(suspects.len()).unwrap_or(u64::MAX);
        let mut already_there = 0;
        let started = Instant::now();
        for (batch, before) in suspects
            .chunks(COMPARED_AT_ONCE)
            .zip((0..).step_by(COMPARED_AT_ONCE))
        {
            let found = importer.compare(batch.to_vec(), &mut |done| {
                hub.change_import(self, |import| {
                    import.stage = Stage::Comparing {
                        done: before + done,
                        total,
                    };
                });
                self.unless_left()
            })?;
            let recognised: Vec<_> = batch
                .iter()
                .zip(found)
                .filter_map(|(file, found)| {
                    let fingerprint = found?;
                    let alike = candidates.get_mut(&file.bytes)?;
                    let twin = alike.iter_mut().find_map(|candidate| {
                        let is_twin = self.fingerprint(candidate) == Some(fingerprint);
                        is_twin.then(|| candidate.file.path.clone())
                    })?;
                    Some(Copied {
                        original: original(file),
                        file: twin,
                        fingerprint,
                    })
                })
                .collect();
            already_there += recognised.len();
            hub.state().store.remember(&self.import, &recognised)?;
        }
        if total > 0 {
            let milliseconds = started.elapsed().as_millis();
            tracing::info!(
                "compared {total} files in {milliseconds} ms, {already_there} are in the library"
            );
        }
        Ok(())
    }

    fn fingerprint(&self, candidate: &mut Candidate) -> Option<Fingerprint> {
        if !self.has(&candidate.file) {
            return None;
        }
        if candidate.fingerprint.is_none() {
            let file = File::open(self.root.join(&candidate.file.path)).ok()?;
            candidate.fingerprint = Fingerprint::of_file(&file).ok();
        }
        candidate.fingerprint
    }

    fn copy(
        self: &Arc<Self>,
        hub: &Hub,
        importer: &mut Importer,
        queued: &Queued,
        stops: u64,
    ) -> Result<(), End> {
        let Some((listed, shot, files)) = self.listed().and_then(|listed| {
            let shot = listed.shots.find(&queued.path)?;
            let files = listed.shots.files(shot)?.to_vec();
            Some((listed, shot, files))
        }) else {
            return Ok(hub.state().store.dequeue(queued)?);
        };
        let before = hub.copied_bytes();
        let after = before + files.iter().map(|file| file.bytes).sum::<u64>();
        let has_stopped = || self.has_stopped(stops);
        match self.transfer(hub, importer, queued, &files, before, &has_stopped) {
            Ok(None) | Err(Failure::Cancelled) => Ok(()),
            Ok(Some(copies)) => {
                hub.record(self, queued, &copies)?;
                hub.state()
                    .finish_shot(self, stops, shot, after, ShotState::Copied);
                Ok(())
            }
            Err(Failure::Skipped(fault)) if self.is_still_at(hub, &listed.address) => {
                tracing::warn!("could not import {}: {fault}", queued.path.display());
                let mut state = hub.state();
                state.store.dequeue(queued)?;
                state.finish_shot(self, stops, shot, after, ShotState::Failed(fault.problem));
                Ok(())
            }
            Err(Failure::Skipped(_)) => Err(End::Disconnected),
            Err(failure) => Err(failure.into()),
        }
    }

    fn transfer(
        self: &Arc<Self>,
        hub: &Hub,
        importer: &mut Importer,
        queued: &Queued,
        files: &[SourceFile],
        before: u64,
        has_stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Copied>>, Failure> {
        let previews = &mut Meanwhile {
            session: self,
            asked: VecDeque::new(),
        };
        let on_progress = &mut |bytes| {
            hub.change_import(self, |import| {
                if let Some(copying) = &mut import.copying
                    && !has_stopped()
                {
                    copying.done_bytes = before + bytes;
                }
            });
            unless(has_stopped())
        };
        let fetched = importer.fetch(files.to_vec(), on_progress, previews)?;
        if has_stopped() {
            return Ok(None);
        }
        let folder = queued
            .folder
            .clone()
            .unwrap_or_else(|| folder_of_day(taken(hub, files, &fetched)));
        let fingerprints = fetched
            .iter()
            .map(|fetched| Fingerprint::of_file(&File::open(fetched)?))
            .collect::<io::Result<Vec<_>>>()
            .map_err(|error| Failure::unexpected(error.to_string()))?;
        let placing = files
            .iter()
            .zip(fetched)
            .zip(&fingerprints)
            .map(|((file, fetched), fingerprint)| {
                Ok(Placing {
                    name: file.path.file_name().unwrap_or_default().to_owned(),
                    twins: hub.twins(self.import.library, file.bytes, *fingerprint)?,
                    fetched,
                })
            })
            .collect::<Result<_, Failure>>()?;
        let places = importer.place(placing, folder)?;
        let copies = files.iter().zip(places).zip(fingerprints);
        Ok(Some(
            copies
                .map(|((file, place), fingerprint)| Copied {
                    original: original(file),
                    file: place,
                    fingerprint,
                })
                .collect(),
        ))
    }
}

pub(crate) fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

const fn unless(is_over: bool) -> ControlFlow<()> {
    if is_over {
        ControlFlow::Break(())
    } else {
        ControlFlow::Continue(())
    }
}

fn taken(hub: &Hub, files: &[SourceFile], fetched: &[PathBuf]) -> LocalTime {
    let outcome = fetched
        .first()
        .map(|lead| hub.pool.run(Task::Inspect(lead.clone())));
    match outcome {
        Some(Outcome::Inspected(inspection)) => inspection.taken,
        Some(Outcome::Written | Outcome::Failed(_) | Outcome::MissingCodec) | None => files
            .first()
            .and_then(SourceFile::time)
            .map_or(LocalTime(0), blikk_media::local_time),
    }
}

fn folder_of_day(taken: LocalTime) -> PathBuf {
    Timestamp::from_second(taken.0)
        .unwrap_or_default()
        .strftime("%Y/%Y-%m-%d")
        .to_string()
        .into()
}

fn preview_name(device: &Device, file: &SourceFile) -> String {
    let original = original(file);
    let mut hash = Sha256::new();
    for part in [
        device.to_string().as_bytes(),
        original.path.as_os_str().as_encoded_bytes(),
        &original.bytes.to_le_bytes(),
        &original.modified.unwrap_or_default().to_le_bytes(),
    ] {
        hash.update(part);
        hash.update([0]);
    }
    HEXLOWER.encode(&hash.finalize())
}

pub(crate) fn free_space(root: &Path) -> io::Result<u64> {
    let volume = rustix::fs::statvfs(root)?;
    Ok(volume.f_bavail.saturating_mul(volume.f_frsize))
}

pub(crate) struct Guest(Arc<Hub>);

impl Guest {
    pub(crate) fn arrive(hub: Arc<Hub>) -> Self {
        hub.state().guests += 1;
        Self(hub)
    }

    pub(crate) const fn hub(&self) -> &Arc<Hub> {
        &self.0
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.guests -= 1;
        if state.guests == 0 {
            state.leave_import();
        }
    }
}

impl Hub {
    pub(crate) fn open_import(
        hub: &Arc<Self>,
        device: Device,
        library: LibraryId,
    ) -> Result<(), Error> {
        let root = hub.locate(library)?;
        if is_empty(&root) && !hub.known(library, &Scopes::everything())?.is_empty() {
            return Err(Error::LibraryEmpty);
        }
        let mut state = hub.state();
        let source = state.source(&device).ok_or(Error::Disconnected)?;
        let phone = state.address_of(&device);
        let scanned = state.scanned(&device)?;
        let import = imports::Import { library, device };
        if let (Some(session), Some(open)) = (&state.session, &state.import) {
            let is_used = session.is_watched.load(Ordering::Relaxed) || open.copying.is_some();
            if session.import == import && is_used {
                session.is_watched.store(true, Ordering::Relaxed);
                return Ok(());
            }
            if open.copying.is_some() {
                return Err(Error::Importing(open.source.name.clone()));
            }
        }
        let (wakes, woken) = unbounded();
        let session = Arc::new(Session {
            import,
            source: source.clone(),
            phone,
            root,
            wakes,
            stops: AtomicU64::new(0),
            is_watched: AtomicBool::new(true),
            listed: Mutex::default(),
            importer: Mutex::default(),
            previews: Mutex::default(),
            folders: Mutex::default(),
        });
        tracing::info!("import from {} into library {}", source.name, library.0);
        let replaced = state.session.replace(Arc::clone(&session));
        if let Some(replaced) = &replaced {
            replaced.close();
        }
        state.set_import(Some(Import {
            source,
            library,
            scanned,
            stage: Stage::Connecting,
            copying: None,
            copied: 0,
            failed: 0,
            left_over: 0,
            left_out: LeftOut::default(),
        }));
        let before = state.importing.take();
        let hub = Arc::clone(hub);
        state.importing = Some(thread::spawn(move || {
            if let Some(replaced) = replaced {
                replaced.stop(Duration::ZERO);
            }
            if before.is_some_and(|before| before.join().is_err()) {
                tracing::error!("the import before this one crashed");
            }
            session.run(&hub, &woken);
        }));
        Ok(())
    }

    fn change_import(&self, session: &Arc<Session>, change: impl FnOnce(&mut Import)) {
        let mut state = self.state();
        if state.is_open(session) {
            state.change_import(change);
        }
    }

    fn show_shots(&self, session: &Arc<Session>, shots: &Shots) -> Result<(), Error> {
        let before = self.state().store.imported(&session.import)?;
        let is_there = |file: &Known| session.has(file);
        let compared = shots.compare(&Seen::new(&before, &is_there));
        let mut state = self.state();
        if !state.is_open(session) {
            return Ok(());
        }
        let mut left_over = 0;
        for queued in state.store.queue(&session.import)? {
            if shots.find(&queued.path).is_some() {
                left_over += 1;
            } else {
                state.store.dequeue(&queued)?;
            }
        }
        let new = compared.iter().filter(|shot| shot.state.can_be_copied());
        tracing::info!("{} shots are not imported yet", new.count());
        state.shots.clone_from(&compared);
        state.tell(Event::Shots(compared));
        state.change_import(|import| {
            import.stage = Stage::Ready;
            import.left_over = left_over;
        });
        Ok(())
    }

    fn next_step(&self, session: &Arc<Session>) -> Result<Step, End> {
        let mut state = self.state();
        if !state.is_open(session) {
            return Ok(Step::Leave);
        }
        if session.listed().is_none() {
            return Ok(Step::List);
        }
        let is_paused = state
            .import
            .as_ref()
            .is_some_and(|import| import.left_over > 0);
        if !is_paused && let Some(queued) = state.store.next_in_queue(&session.import)? {
            let stops = session.stops.load(Ordering::Relaxed);
            return Ok(Step::Copy { queued, stops });
        }
        state.change_import(|import| {
            if import.copying.take().is_some() {
                tracing::info!("copied {}, failed {}", import.copied, import.failed);
            }
        });
        if session.is_watched.load(Ordering::Relaxed) {
            return Ok(Step::Wait);
        }
        state.end_import(session, End::Left);
        Ok(Step::Leave)
    }

    fn copied_bytes(&self) -> u64 {
        let state = self.state();
        let copying = state.import.as_ref().and_then(|import| import.copying);
        copying.unwrap_or_default().done_bytes
    }

    fn twins(
        &self,
        library: LibraryId,
        bytes: u64,
        fingerprint: Fingerprint,
    ) -> Result<Vec<PathBuf>, Failure> {
        let twins = self.state().store.twins(library, bytes, fingerprint);
        twins.map_err(|error| Failure::unexpected(format!("could not look for copies: {error}")))
    }

    fn record(&self, session: &Session, queued: &Queued, copies: &[Copied]) -> Result<(), End> {
        let mut scopes = Scopes::default();
        for copy in copies {
            scopes.add(copy.file.clone());
        }
        let added = scan(&session.root, &scopes)?.found;
        let is_added = |copy: &&Copied| added.iter().any(|found| found.path == copy.file);
        if let Some(lost) = copies.iter().find(|copy| !is_added(copy)) {
            let reason = format!("{} disappeared from the library", lost.file.display());
            return Err(Failure::unexpected(reason).into());
        }
        let mut state = self.state();
        let change = state
            .store
            .finish_import(&session.import, queued, copies, &added)?;
        state.show(change)?;
        state.refresh_albums()?;
        let touched = copies.iter().map(|copy| session.root.join(&copy.file));
        state.touch(session.import.library, touched.collect());
        Ok(())
    }

    pub(crate) fn preview(&self, shot: ShotId) -> Result<PathBuf, Error> {
        let (session, listed) = self.open_listing()?;
        let lead = listed.shots.lead(shot).ok_or(Error::Gone)?;
        let folder = self.paths.cache.join(cache::IMPORT);
        fs::create_dir_all(&folder)?;
        let name = preview_name(&session.import.device, lead);
        let target = folder.join(format!("{name}.jpg"));
        self.produce(target, |target| match &listed.address {
            Address::Drive(root) => self.perform(Task::Draw {
                file: root.join(&lead.path),
                target,
            }),
            Address::Android { .. } | Address::Iphone { .. } => {
                match self.draw_part(&session, &listed, lead, Extent::Beginning, &target) {
                    Err(Error::Unreadable(_) | Error::Device(Failure::Skipped(_))) => {
                        self.draw_part(&session, &listed, lead, Extent::Enough, &target)
                    }
                    drawn => drawn,
                }
            }
        })
    }

    pub(crate) fn open_listing(&self) -> Result<(Arc<Session>, Arc<Listed>), Error> {
        let session = self.state().session.clone().ok_or(Error::NoImport)?;
        let listed = session.listed().ok_or(Error::NoImport)?;
        Ok((session, listed))
    }

    pub(crate) fn excerpt(
        &self,
        session: &Arc<Session>,
        file: &SourceFile,
        extent: Extent,
    ) -> Result<Excerpt, Error> {
        self.want(session, &session.previews, (file.clone(), extent))
    }

    fn draw_part(
        &self,
        session: &Arc<Session>,
        listed: &Listed,
        file: &SourceFile,
        extent: Extent,
        target: &Path,
    ) -> Result<(), Error> {
        let is_thumbnail =
            extent == Extent::Beginning && matches!(listed.address, Address::Iphone { .. });
        let extension = if is_thumbnail {
            OsStr::new("jpg")
        } else {
            file.path.extension().unwrap_or_default()
        };
        let suffix = [OsStr::new("."), extension].join(OsStr::new(""));
        let excerpt = self.excerpt(session, file, extent)?;
        let folder = self.paths.cache.join(cache::IMPORT);
        let part = tempfile::Builder::new()
            .suffix(&suffix)
            .tempfile_in(folder)?;
        excerpt.write_to(part.as_file())?;
        let (file, target) = (part.path().to_owned(), target.to_owned());
        self.perform(match extent {
            Extent::Beginning if is_thumbnail => Task::DrawFromSmaller { file, target },
            Extent::Beginning => Task::DrawFromBeginning { file, target },
            Extent::Enough | Extent::Part { .. } => Task::Draw { file, target },
        })
    }

    fn want<Q, A>(
        &self,
        session: &Arc<Session>,
        queue: &Mutex<Vec<Wanted<Q, A>>>,
        what: Q,
    ) -> Result<A, Error> {
        let (answer, answered) = bounded(1);
        {
            let state = self.state();
            if !state.is_open(session) {
                return Err(Error::NoImport);
            }
            lock(queue).push(Wanted { what, answer });
        }
        session.wake();
        let answer = answered.recv().map_err(|_closed| Error::NoImport)?;
        Ok(answer?)
    }

    pub(crate) fn folders(&self, parent: PathBuf) -> Result<Vec<PathBuf>, Error> {
        let session = self.state().session.clone().ok_or(Error::NoImport)?;
        self.want(&session, &session.folders, parent)
    }

    pub(crate) fn scan(&self, scanned: Scanned) -> Result<(), Error> {
        let mut state = self.state();
        let session = state.session.clone().ok_or(Error::NoImport)?;
        let import = state.import.as_ref().ok_or(Error::NoImport)?;
        if import.copying.is_some() {
            return Err(Error::Importing(import.source.name.clone()));
        }
        if scanned.is_empty() || import.stage != Stage::Ready {
            return Err(Error::NoImport);
        }
        tracing::info!("the folders of {} were changed", session.source.name);
        state.store.set_scanned(&session.import.device, &scanned)?;
        *lock(&session.listed) = None;
        state.change_import(|import| {
            import.scanned = scanned;
            import.stage = Stage::Listing { found: 0 };
            import.left_out = LeftOut::default();
        });
        state.clear_shots();
        session.wake();
        Ok(())
    }

    pub(crate) fn copy(&self, copy: Copy) -> Result<(), Error> {
        let album = match copy.album {
            Some(AlbumChoice::New(name)) => Some(AlbumChoice::New(named(&name)?)),
            album => album,
        };
        let chosen: HashSet<_> = copy.shots.into_iter().collect();
        let session = self.state().session.clone().ok_or(Error::NoImport)?;
        let free = free_space(&session.root)?;
        let mut state = self.state();
        if !state.is_open(&session) {
            return Err(Error::NoImport);
        }
        let listed = session.listed().ok_or(Error::NoImport)?;
        let chosen = state
            .shots
            .iter()
            .filter(|shot| chosen.contains(&shot.id) && shot.state.can_be_copied());
        let mut needed = 0;
        let mut paths = Vec::new();
        for shot in chosen {
            needed += shot.bytes;
            paths.extend(listed.shots.lead(shot.id).map(|lead| lead.path.clone()));
        }
        let copying = state.import.as_ref().and_then(|import| import.copying);
        let copying = copying.unwrap_or_default();
        needed += copying.total_bytes.saturating_sub(copying.done_bytes);
        let missing = needed.saturating_sub(free);
        if missing > 0 {
            return Err(Error::Full(missing));
        }
        tracing::info!("copying {} shots, {needed} bytes", paths.len());
        let folder = copy.folder.map(PathBuf::from);
        state
            .store
            .enqueue(&session.import, &paths, folder.as_deref(), album.as_ref())?;
        state.start_copying(&session, &listed)?;
        state.refresh_albums()
    }

    pub(crate) fn continue_copying(&self) -> Result<(), Error> {
        let mut state = self.state();
        let session = state.session.clone().ok_or(Error::NoImport)?;
        let listed = session.listed().ok_or(Error::NoImport)?;
        state.start_copying(&session, &listed)
    }

    pub(crate) fn stop_copying(&self) -> Result<(), Error> {
        let mut state = self.state();
        let session = state.session.clone().ok_or(Error::NoImport)?;
        state.store.clear_queue(&session.import)?;
        tracing::info!("stopped copying");
        session.stops.fetch_add(1, Ordering::Relaxed);
        let waiting: Vec<_> = state
            .shots
            .iter()
            .filter(|shot| shot.state == ShotState::Waiting)
            .map(|shot| (shot.id, ShotState::New))
            .collect();
        state.set_shots(waiting);
        state.change_import(|import| {
            import.copying = None;
            import.left_over = 0;
        });
        session.wake();
        Ok(())
    }
}

impl State {
    fn is_open(&self, session: &Arc<Session>) -> bool {
        self.session
            .as_ref()
            .is_some_and(|open| Arc::ptr_eq(open, session))
    }

    fn source(&self, device: &Device) -> Option<Source> {
        self.sources
            .iter()
            .find(|source| source.device == *device)
            .cloned()
    }

    fn set_import(&mut self, import: Option<Import>) {
        self.import.clone_from(&import);
        self.tell(Event::Import(import));
        self.clear_shots();
    }

    fn scanned(&self, device: &Device) -> Result<Scanned, Error> {
        let chosen = self.store.scanned(device)?;
        Ok(chosen.unwrap_or_else(|| Scanned::usual(device)))
    }

    fn clear_shots(&mut self) {
        if !self.shots.is_empty() {
            self.shots = Vec::new();
            self.tell(Event::Shots(Vec::new()));
        }
    }

    fn change_import(&mut self, change: impl FnOnce(&mut Import)) {
        let Some(import) = &mut self.import else {
            return;
        };
        let before = import.clone();
        change(import);
        if *import != before {
            let import = import.clone();
            self.tell(Event::Import(Some(import)));
        }
    }

    pub(crate) fn leave_import(&mut self) {
        if let Some(session) = &self.session {
            session.is_watched.store(false, Ordering::Relaxed);
            session.wake();
        } else if self.import.is_some() {
            self.set_import(None);
        }
    }

    pub(crate) fn drop_import(&mut self, library: LibraryId) -> Option<Arc<Session>> {
        let session = self
            .session
            .take_if(|session| session.import.library == library)?;
        session.close();
        self.set_import(None);
        Some(session)
    }

    pub(crate) fn end_disconnected_import(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let device = &session.import.device;
        if self.source(device).is_none() || self.address_of(device) != session.phone {
            self.end_import(&session, End::Disconnected);
        }
    }

    fn end_import(&mut self, session: &Arc<Session>, end: End) {
        if !self.is_open(session) {
            return;
        }
        self.session = None;
        session.close();
        let Some(mut import) = self.import.take() else {
            return;
        };
        import.copying = None;
        let fault = match end {
            End::Left => {
                tracing::info!("the import from {} is closed", import.source.name);
                import.stage = Stage::Closed;
                let is_worth_telling = import.copied + import.failed > 0;
                return self.set_import(is_worth_telling.then_some(import));
            }
            End::Disconnected => Fault {
                problem: Problem::Disconnected,
                detail: "it was disconnected".to_owned(),
            },
            End::Broken(fault) => fault,
        };
        tracing::warn!("the import from {} ended: {fault}", import.source.name);
        import.stage = Stage::Failed(fault.problem);
        self.set_import(Some(import));
    }

    fn shot(&mut self, id: ShotId) -> Option<&mut Shot> {
        self.shots.get_mut(usize::try_from(id.0).ok()?)
    }

    fn set_shots(&mut self, states: Vec<(ShotId, ShotState)>) {
        for (id, state) in &states {
            if let Some(shot) = self.shot(*id) {
                shot.state.clone_from(state);
            }
        }
        if !states.is_empty() {
            self.tell(Event::ShotStates(states));
        }
    }

    fn start_copying(&mut self, session: &Session, listed: &Listed) -> Result<(), Error> {
        let queue: HashSet<_> = self
            .store
            .queue(&session.import)?
            .iter()
            .filter_map(|queued| listed.shots.find(&queued.path))
            .collect();
        let mut added = Copying::default();
        let mut waiting = Vec::new();
        for shot in &self.shots {
            if queue.contains(&shot.id) && shot.state != ShotState::Waiting {
                added.total += 1;
                added.total_bytes += shot.bytes;
                waiting.push((shot.id, ShotState::Waiting));
            }
        }
        self.set_shots(waiting);
        self.change_import(|import| {
            let copying = import.copying.get_or_insert_default();
            copying.total += added.total;
            copying.total_bytes += added.total_bytes;
            import.left_over = 0;
        });
        session.wake();
        Ok(())
    }

    fn finish_shot(
        &mut self,
        session: &Arc<Session>,
        stops: u64,
        shot: ShotId,
        done_bytes: u64,
        state: ShotState,
    ) {
        if !self.is_open(session) {
            return;
        }
        let is_copied = state == ShotState::Copied;
        let is_wanted = !session.has_stopped(stops);
        let is_waiting = self
            .shot(shot)
            .is_some_and(|shot| shot.state == ShotState::Waiting);
        if is_waiting != is_wanted || !(is_wanted || is_copied) {
            return;
        }
        self.set_shots(vec![(shot, state)]);
        self.change_import(|import| {
            if is_copied {
                import.copied += 1;
            } else {
                import.failed += 1;
            }
            if let Some(copying) = &mut import.copying
                && is_wanted
            {
                copying.done += 1;
                copying.done_bytes = done_bytes;
            }
        });
    }
}
