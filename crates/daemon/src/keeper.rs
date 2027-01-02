use std::cell::{Cell, RefCell};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use blikk_core::item::{Inspection, LocalTime, Place, Presence, Thumbnail};
use blikk_library::reconcile::reconcile;
use blikk_library::scan::{is_hidden, scan};
use blikk_library::scope::Scopes;
use blikk_library::store::{Job, StoredLibrary, Unfinished, version};
use blikk_log::Repeated;
use crossbeam_channel::{Receiver, Sender, after, never, select, tick, unbounded};
use notify::{Config, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};

use crate::hub::{Error, Hub};
use crate::volumes;
use crate::worker::{Outcome, Task};

const QUIET: Duration = Duration::from_millis(150);
const LONGEST_BURST: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(2);
const UNWATCHED: Duration = Duration::from_mins(5);
const TASKS_PER_WORKER: usize = 8;
const UNMOUNT: &str = "unmount";
const NANOSECONDS: i64 = 1_000_000_000;

#[derive(Debug)]
pub(crate) enum Signal {
    Touched(Vec<PathBuf>),
    Overflowed,
    MountsChanged,
    Unmounted,
    Stop,
}

enum Next {
    Update(Scopes),
    Reopen,
    Stop,
}

pub(crate) fn start(hub: Arc<Hub>, library: StoredLibrary) -> Sender<Signal> {
    let (sender, signals) = unbounded();
    let watcher_sender = sender.clone();
    thread::spawn(move || {
        let keeper = Keeper {
            hub,
            library,
            signals,
            sender: watcher_sender,
            failures: RefCell::default(),
        };
        keeper.run();
    });
    sender
}

struct Visit {
    root: PathBuf,
    device: u64,
    watcher: Option<RecommendedWatcher>,
    has_had_files: Cell<bool>,
}

struct Keeper {
    hub: Arc<Hub>,
    library: StoredLibrary,
    signals: Receiver<Signal>,
    sender: Sender<Signal>,
    failures: RefCell<Repeated>,
}

impl Keeper {
    fn run(&self) {
        loop {
            let next = match volumes::resolve(&self.library.place) {
                Some(root) => self.visit(root),
                None => self.wait_for_drive(),
            };
            match next {
                Next::Stop => return,
                Next::Reopen | Next::Update(_) => {}
            }
        }
    }

    fn wait_for_drive(&self) -> Next {
        self.hub.set_progress(self.library.id, None);
        self.hub.set_presence(self.library.id, Presence::Offline);
        let retry = tick(RETRY);
        loop {
            select! {
                recv(self.signals) -> signal => match signal {
                    Ok(Signal::MountsChanged) => return Next::Reopen,
                    Ok(Signal::Touched(_) | Signal::Overflowed | Signal::Unmounted) => {}
                    Ok(Signal::Stop) | Err(_) => return Next::Stop,
                },
                recv(retry) -> _ => {
                    if volumes::resolve(&self.library.place).is_some() {
                        return Next::Reopen;
                    }
                }
            }
        }
    }

    fn visit(&self, root: PathBuf) -> Next {
        let Some(device) = device(&root) else {
            return self.wait_for_drive();
        };
        let watcher = self.watch(&root).inspect_err(|error| {
            self.failures.borrow_mut().warn(format!(
                "changes in {} are only noticed every few minutes: {error}",
                root.display()
            ));
        });
        self.follow(&Visit {
            root,
            device,
            watcher: watcher.ok(),
            has_had_files: Cell::new(false),
        })
    }

    fn follow(&self, visit: &Visit) -> Next {
        self.hub.set_presence(self.library.id, Presence::Online);
        if let Err(error) = self.hub.redraw_lost(self.library.id) {
            tracing::error!("could not check the thumbnails: {error}");
        }
        let mut scopes = Scopes::everything();
        loop {
            if !self.is_connected(visit) {
                return Next::Reopen;
            }
            if let Err(error) = self.update(visit, &scopes) {
                tracing::error!("could not update {}: {error}", self.library.name);
            }
            match self.work(visit) {
                Next::Update(touched) => scopes = touched,
                next @ (Next::Reopen | Next::Stop) => return next,
            }
        }
    }

    fn is_connected(&self, visit: &Visit) -> bool {
        volumes::resolve(&self.library.place)
            .is_some_and(|now| now == visit.root && device(&now) == Some(visit.device))
    }

    fn watch(&self, root: &Path) -> notify::Result<RecommendedWatcher> {
        let sender = self.sender.clone();
        let folder = root.to_owned();
        let handler = move |event: notify::Result<Event>| {
            let signal = match event {
                Ok(event) if event.need_rescan() => Signal::Overflowed,
                Ok(event) if event.info() == Some(UNMOUNT) => {
                    if !event.paths.contains(&folder) {
                        return;
                    }
                    Signal::Unmounted
                }
                Ok(event) => Signal::Touched(event.paths),
                Err(_) => Signal::Overflowed,
            };
            drop(sender.send(signal));
        };
        let config = Config::default()
            .with_follow_symlinks(false)
            .with_event_kinds(EventKindMask::CORE);
        let mut watcher = RecommendedWatcher::new(handler, config)?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        Ok(watcher)
    }

    #[tracing::instrument(level = "debug", skip_all, fields(library = self.library.name))]
    fn update(&self, visit: &Visit, scopes: &Scopes) -> Result<(), Error> {
        let mut known = self.hub.known(self.library.id, scopes)?;
        let scan = scan(&visit.root, scopes)?;
        known.retain(|known| {
            !scan
                .unreadable
                .iter()
                .any(|folder| known.path.starts_with(folder))
        });
        let looks_unmounted = matches!(self.library.place, Place::Folder(_))
            && !visit.has_had_files.get()
            && scan.found.is_empty()
            && is_empty(&visit.root);
        if !known.is_empty() && (looks_unmounted || !self.is_connected(visit)) {
            return Ok(());
        }
        if !scan.found.is_empty() {
            visit.has_had_files.set(true);
        }
        let plan = reconcile(known, scan.found);
        if !plan.is_empty() {
            tracing::info!(
                "{}: {} files added, {} changed, {} moved, {} gone",
                self.library.name,
                plan.added.len(),
                plan.changed.len(),
                plan.moved.len(),
                plan.removed.len()
            );
            self.hub.apply(self.library.id, &plan)?;
        }
        Ok(())
    }

    fn work(&self, visit: &Visit) -> Next {
        let mut left = self.unfinished();
        let mut all = left;
        let started = Instant::now();
        let mut touched = Scopes::default();
        while let Ok(signal) = self.signals.try_recv() {
            if let Some(next) = self.receive(visit, signal, &mut touched) {
                return next;
            }
        }
        while touched.is_empty() {
            match self.advance(visit) {
                Ok(true) => {
                    let now = self.unfinished();
                    all = all.with_new(left, now);
                    left = now;
                    let progress = all.progress(left);
                    self.hub.set_progress(self.library.id, Some(progress));
                }
                Ok(false) => break,
                Err(error) => {
                    tracing::error!("could not read {}: {error}", self.library.name);
                    break;
                }
            }
            if !self.is_connected(visit) {
                return Next::Reopen;
            }
            while let Ok(signal) = self.signals.try_recv() {
                if let Some(next) = self.receive(visit, signal, &mut touched) {
                    return next;
                }
            }
        }
        if touched.is_empty() {
            self.hub.set_progress(self.library.id, None);
            if all.files > 0 {
                let seconds = started.elapsed().as_secs();
                let (files, name) = (all.files, &self.library.name);
                tracing::info!("read {files} files of {name} in {seconds} s");
            }
        }
        self.settle(visit, touched)
    }

    fn settle(&self, visit: &Visit, mut touched: Scopes) -> Next {
        let is_time = visit
            .watcher
            .as_ref()
            .map_or_else(|| after(UNWATCHED), |_| never());
        while touched.is_empty() {
            let signal = select! {
                recv(self.signals) -> signal => signal,
                recv(is_time) -> _ => return Next::Reopen,
            };
            let Ok(signal) = signal else {
                return Next::Stop;
            };
            if let Some(next) = self.receive(visit, signal, &mut touched) {
                return next;
            }
        }
        let started = Instant::now();
        while started.elapsed() < LONGEST_BURST {
            let Ok(signal) = self.signals.recv_timeout(QUIET) else {
                break;
            };
            if let Some(next) = self.receive(visit, signal, &mut touched) {
                return next;
            }
        }
        Next::Update(touched)
    }

    fn receive(&self, visit: &Visit, signal: Signal, touched: &mut Scopes) -> Option<Next> {
        match signal {
            Signal::Touched(paths) => {
                for path in paths {
                    if let Ok(path) = path.strip_prefix(&visit.root)
                        && !path.iter().any(is_hidden)
                    {
                        touched.add(path.to_owned());
                    }
                }
                None
            }
            Signal::Overflowed => {
                *touched = Scopes::everything();
                None
            }
            Signal::MountsChanged => (!self.is_connected(visit)).then_some(Next::Reopen),
            Signal::Unmounted => Some(Next::Reopen),
            Signal::Stop => Some(Next::Stop),
        }
    }

    fn unfinished(&self) -> Unfinished {
        self.hub
            .unfinished(self.library.id)
            .inspect_err(|error| tracing::error!("{error}"))
            .unwrap_or_default()
    }

    fn advance(&self, visit: &Visit) -> Result<bool, Error> {
        let limit = u32::try_from(self.hub.pool.size() * TASKS_PER_WORKER).unwrap_or(u32::MAX);
        let to_inspect = self.hub.to_inspect(self.library.id, limit)?;
        if !to_inspect.is_empty() {
            self.inspect(visit, to_inspect)?;
            return Ok(true);
        }
        let to_draw = self.hub.to_draw(self.library.id, limit)?;
        if to_draw.is_empty() {
            return Ok(false);
        }
        self.draw(visit, to_draw)?;
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all, fields(files = jobs.len()))]
    fn inspect(&self, visit: &Visit, jobs: Vec<Job>) -> Result<(), Error> {
        let tasks = jobs
            .iter()
            .map(|job| Task::Inspect(visit.root.join(&job.path)));
        let outcomes = self.hub.pool.run_all(tasks);
        if !self.is_connected(visit) {
            return Ok(());
        }
        let results: Vec<_> = jobs
            .into_iter()
            .zip(outcomes)
            .map(|(job, outcome)| {
                let inspection = match outcome {
                    Outcome::Inspected(inspection) => inspection,
                    Outcome::Written | Outcome::Failed(_) | Outcome::MissingCodec => Inspection {
                        taken: LocalTime(job.stamp.modified / NANOSECONDS),
                        size: None,
                        milliseconds: None,
                        motion: None,
                        fingerprint: None,
                    },
                };
                (job, inspection)
            })
            .collect();
        self.hub.inspected(&results)
    }

    #[tracing::instrument(level = "debug", skip_all, fields(files = jobs.len()))]
    fn draw(&self, visit: &Visit, jobs: Vec<Job>) -> Result<(), Error> {
        let tasks = jobs.iter().map(|job| Task::Draw {
            file: visit.root.join(&job.path),
            target: self.hub.paths.thumbnail(job.id, version(&job.stamp)),
        });
        let outcomes = self.hub.pool.run_all(tasks);
        if !self.is_connected(visit) {
            return Ok(());
        }
        let mut failures = jobs.iter().zip(&outcomes).filter_map(|(job, outcome)| {
            let reason = match outcome {
                Outcome::Failed(reason) => reason,
                Outcome::MissingCodec => "a plug-in for it is not installed",
                Outcome::Written | Outcome::Inspected(_) => return None,
            };
            Some((&job.path, reason))
        });
        if let Some((path, reason)) = failures.next() {
            let more = failures.count();
            tracing::warn!(
                "no thumbnail for {} and {more} others: {reason}",
                path.display()
            );
        }
        let results: Vec<_> = jobs
            .into_iter()
            .zip(outcomes)
            .map(|(job, outcome)| {
                let thumbnail = match outcome {
                    Outcome::Written => Thumbnail::Ready {
                        version: version(&job.stamp),
                    },
                    Outcome::MissingCodec => Thumbnail::MissingCodec,
                    Outcome::Failed(_) | Outcome::Inspected(_) => Thumbnail::Failed,
                };
                (job, thumbnail)
            })
            .collect();
        self.hub.drawn(&results)
    }
}

fn device(folder: &Path) -> Option<u64> {
    folder.metadata().ok().map(|metadata| metadata.dev())
}

pub(crate) fn is_empty(folder: &Path) -> bool {
    folder
        .read_dir()
        .is_ok_and(|mut entries| entries.next().is_none())
}
