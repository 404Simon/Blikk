use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use blikk_core::item::{Inspection, LocalTime, Place, Presence, Progress};
use blikk_library::reconcile::reconcile;
use blikk_library::scan::scan;
use blikk_library::scope::Scopes;
use blikk_library::store::{Job, StoredLibrary, version};
use crossbeam_channel::{Receiver, Sender, never, select, tick, unbounded};
use notify::{Config, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};

use crate::hub::{Error, Hub};
use crate::volumes;
use crate::worker::{Outcome, Task};

const QUIET: Duration = Duration::from_millis(150);
const LONGEST_BURST: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(2);
const TASKS_PER_WORKER: usize = 8;
const NANOSECONDS: i64 = 1_000_000_000;

#[derive(Debug)]
pub(crate) enum Signal {
    Touched(Vec<PathBuf>),
    Overflowed,
    MountsChanged,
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
        };
        keeper.run();
    });
    sender
}

struct Keeper {
    hub: Arc<Hub>,
    library: StoredLibrary,
    signals: Receiver<Signal>,
    sender: Sender<Signal>,
}

impl Keeper {
    fn run(&self) {
        loop {
            let next = match volumes::resolve(&self.library.place) {
                Some(root) => self.follow(&root),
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
        let retry = match self.library.place {
            Place::Folder(_) => tick(RETRY),
            Place::Drive { .. } => never(),
        };
        loop {
            select! {
                recv(self.signals) -> signal => match signal {
                    Ok(Signal::MountsChanged) => return Next::Reopen,
                    Ok(Signal::Touched(_) | Signal::Overflowed) => {}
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

    fn follow(&self, root: &Path) -> Next {
        let _watcher = self.watch(root).inspect_err(|error| {
            tracing::warn!("changes in {} go unnoticed: {error}", root.display());
        });
        self.hub.set_presence(self.library.id, Presence::Online);
        if let Err(error) = self.hub.redraw_lost(self.library.id) {
            tracing::error!("could not check the thumbnails: {error}");
        }
        let mut scopes = Scopes::everything();
        loop {
            if !self.is_connected(root) {
                return Next::Reopen;
            }
            if let Err(error) = self.update(root, &scopes) {
                tracing::error!("could not update {}: {error}", self.library.name);
            }
            match self.work(root) {
                Next::Update(touched) => scopes = touched,
                next @ (Next::Reopen | Next::Stop) => return next,
            }
        }
    }

    fn is_connected(&self, root: &Path) -> bool {
        volumes::resolve(&self.library.place).is_some_and(|now| now == root)
    }

    fn watch(&self, root: &Path) -> notify::Result<RecommendedWatcher> {
        let sender = self.sender.clone();
        let handler = move |event: notify::Result<Event>| {
            let signal = match event {
                Ok(event) if event.need_rescan() => Signal::Overflowed,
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
    fn update(&self, root: &Path, scopes: &Scopes) -> Result<(), Error> {
        let mut known = self.hub.known(self.library.id, scopes)?;
        let scan = scan(root, scopes)?;
        known.retain(|known| {
            !scan
                .unreadable
                .iter()
                .any(|folder| known.path.starts_with(folder))
        });
        let looks_unmounted = matches!(self.library.place, Place::Folder(_))
            && scan.found.is_empty()
            && is_empty(root);
        if !known.is_empty() && (looks_unmounted || !self.is_connected(root)) {
            return Ok(());
        }
        let plan = reconcile(known, scan.found);
        if !plan.is_empty() {
            self.hub.apply(self.library.id, &plan)?;
        }
        Ok(())
    }

    fn work(&self, root: &Path) -> Next {
        let total = self.unfinished();
        let mut touched = Scopes::default();
        while let Ok(signal) = self.signals.try_recv() {
            if let Some(next) = self.receive(root, signal, &mut touched) {
                return next;
            }
        }
        while touched.is_empty() {
            match self.advance(root) {
                Ok(true) => self.report(total),
                Ok(false) => break,
                Err(error) => {
                    tracing::error!("could not read {}: {error}", self.library.name);
                    break;
                }
            }
            if !self.is_connected(root) {
                return Next::Reopen;
            }
            while let Ok(signal) = self.signals.try_recv() {
                if let Some(next) = self.receive(root, signal, &mut touched) {
                    return next;
                }
            }
        }
        if touched.is_empty() {
            self.hub.set_progress(self.library.id, None);
        }
        self.settle(root, touched)
    }

    fn settle(&self, root: &Path, mut touched: Scopes) -> Next {
        while touched.is_empty() {
            let Ok(signal) = self.signals.recv() else {
                return Next::Stop;
            };
            if let Some(next) = self.receive(root, signal, &mut touched) {
                return next;
            }
        }
        let started = Instant::now();
        while started.elapsed() < LONGEST_BURST {
            let Ok(signal) = self.signals.recv_timeout(QUIET) else {
                break;
            };
            if let Some(next) = self.receive(root, signal, &mut touched) {
                return next;
            }
        }
        Next::Update(touched)
    }

    fn receive(&self, root: &Path, signal: Signal, touched: &mut Scopes) -> Option<Next> {
        match signal {
            Signal::Touched(paths) => {
                for path in paths {
                    if let Ok(path) = path.strip_prefix(root)
                        && !is_hidden(path)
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
            Signal::MountsChanged => (!self.is_connected(root)).then_some(Next::Reopen),
            Signal::Stop => Some(Next::Stop),
        }
    }

    fn unfinished(&self) -> u64 {
        self.hub
            .unfinished(self.library.id)
            .inspect_err(|error| tracing::error!("{error}"))
            .unwrap_or_default()
    }

    fn report(&self, total: u64) {
        let left = self.unfinished();
        let progress = Progress {
            done: total.saturating_sub(left),
            total: total.max(left),
        };
        self.hub.set_progress(self.library.id, Some(progress));
    }

    fn advance(&self, root: &Path) -> Result<bool, Error> {
        let limit = u32::try_from(self.hub.pool.size() * TASKS_PER_WORKER).unwrap_or(u32::MAX);
        let to_inspect = self.hub.to_inspect(self.library.id, limit)?;
        if !to_inspect.is_empty() {
            self.inspect(root, to_inspect)?;
            return Ok(true);
        }
        let to_draw = self.hub.to_draw(self.library.id, limit)?;
        if to_draw.is_empty() {
            return Ok(false);
        }
        self.draw(root, to_draw)?;
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all, fields(files = jobs.len()))]
    fn inspect(&self, root: &Path, jobs: Vec<Job>) -> Result<(), Error> {
        let tasks = jobs.iter().map(|job| Task::Inspect(root.join(&job.path)));
        let outcomes = self.hub.pool.run_all(tasks);
        if !self.is_connected(root) {
            return Ok(());
        }
        let results: Vec<_> = jobs
            .into_iter()
            .zip(outcomes)
            .map(|(job, outcome)| {
                let inspection = match outcome {
                    Outcome::Inspected(inspection) => inspection,
                    Outcome::Written | Outcome::Failed(_) => Inspection {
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
    fn draw(&self, root: &Path, jobs: Vec<Job>) -> Result<(), Error> {
        let tasks = jobs.iter().map(|job| Task::Draw {
            file: root.join(&job.path),
            target: self.hub.paths.thumbnail(job.id, version(&job.stamp)),
        });
        let outcomes = self.hub.pool.run_all(tasks);
        if !self.is_connected(root) {
            return Ok(());
        }
        let results: Vec<_> = jobs
            .into_iter()
            .zip(outcomes)
            .map(|(job, outcome)| {
                if let Outcome::Failed(reason) = &outcome {
                    tracing::info!("no thumbnail for {}: {reason}", job.path.display());
                }
                (job, matches!(outcome, Outcome::Written))
            })
            .collect();
        self.hub.drawn(&results)
    }
}

fn is_hidden(path: &Path) -> bool {
    path.iter()
        .any(|name| name.as_encoded_bytes().starts_with(b"."))
}

pub(crate) fn is_empty(folder: &Path) -> bool {
    folder
        .read_dir()
        .is_ok_and(|mut entries| entries.next().is_none())
}
