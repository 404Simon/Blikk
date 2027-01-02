use std::io::{self, Read, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::frame;
use blikk_core::problem::Problem;
use blikk_core::scanned::Scanned;
use crossbeam_channel::{Receiver, unbounded};
use landlock::RulesetStatus;
use serde::{Deserialize, Serialize};

use crate::android::Android;
use crate::confine;
use crate::drive::Drive;
use crate::excerpt::Excerpt;
use crate::iphone::Iphone;
use crate::shelf::{Placing, Shelf};
use crate::source::{Error, Extent, Listing, Obstacle, Result, Source, SourceFile};

pub const COMMAND: &str = "import";
const DEVICES: &str = "/dev";
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(500);
const LAST_IMPORT_ENDS_WITHIN: Duration = Duration::from_secs(10);
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Address {
    Drive(#[serde(with = "blikk_core::raw")] PathBuf),
    Android { location: u64 },
    Iphone { udid: String, device: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opening {
    pub address: Address,
    #[serde(with = "blikk_core::raw")]
    pub library: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Order {
    Reach,
    List(Scanned),
    Folders(#[serde(with = "blikk_core::raw")] PathBuf),
    Compare(Vec<SourceFile>),
    Preview(SourceFile, Extent),
    Fetch(Vec<SourceFile>),
    Place {
        files: Vec<Placing>,
        #[serde(with = "blikk_core::raw")]
        folder: PathBuf,
    },
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Report {
    Progress(u64),
    Reached(Option<Obstacle>),
    Opened,
    Listed(Listing),
    Folders(#[serde(with = "blikk_core::raw")] Vec<PathBuf>),
    Compared(Vec<Option<Fingerprint>>),
    Previewed(Answer<Excerpt>),
    Fetched(#[serde(with = "blikk_core::raw")] Vec<PathBuf>),
    Placed(#[serde(with = "blikk_core::raw")] Vec<PathBuf>),
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Failure {
    #[error("the import was cancelled")]
    Cancelled,
    #[error("the device was disconnected")]
    Disconnected,
    #[error(transparent)]
    Broken(Fault),
    #[error(transparent)]
    Skipped(Fault),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{detail}")]
pub struct Fault {
    pub problem: Problem,
    pub detail: String,
}

impl Failure {
    pub fn unexpected(detail: impl Into<String>) -> Self {
        Self::Broken(Fault {
            problem: Problem::Unexpected,
            detail: detail.into(),
        })
    }
}

impl From<&Error> for Failure {
    fn from(error: &Error) -> Self {
        let problem = match error {
            Error::Cancelled => return Self::Cancelled,
            Error::Disconnected => return Self::Disconnected,
            Error::InUse => Problem::InUse,
            Error::Forbidden => Problem::Forbidden,
            Error::Untrusted => Problem::Untrusted,
            Error::Unresponsive => Problem::Unresponsive,
            Error::Unreadable(_) => Problem::Unreadable,
            Error::Changed => Problem::Changed,
            Error::Damaged => Problem::Damaged,
            Error::Raced => Problem::Raced,
            Error::Overlapping => Problem::LibraryOnDevice,
            Error::Busy => Problem::Busy,
            Error::Full => Problem::Full,
            Error::Unwritable(_) => Problem::Unwritable,
        };
        let fault = Fault {
            problem,
            detail: error.to_string(),
        };
        if error.ends_the_import() {
            Self::Broken(fault)
        } else {
            Self::Skipped(fault)
        }
    }
}

pub fn run(mut input: impl Read + Send + 'static, mut output: impl Write) -> io::Result<()> {
    let Some(opening) = frame::read::<Opening>(&mut input)? else {
        return Ok(());
    };
    let importer = match open(&opening) {
        Ok(importer) => importer,
        Err(error) => return frame::write(&mut output, &Report::Failed(Failure::from(&error))),
    };
    frame::write(&mut output, &Report::Opened)?;
    importer.serve(input, output)
}

fn open(opening: &Opening) -> Result<Importer> {
    let source: Box<dyn Source> = match &opening.address {
        Address::Drive(root) => {
            if overlap(root, &opening.library)? {
                return Err(Error::Overlapping);
            }
            Box::new(Drive::new(root.clone()))
        }
        Address::Android { location } => Box::new(Android::new(*location)),
        Address::Iphone { udid, device } => Box::new(Iphone::open(udid.clone(), *device)?),
    };
    let unfinished = Shelf::prepare(&opening.library)?;
    let status = confine::to_adding(&opening.library, &[&unfinished, Path::new(DEVICES)])
        .map_err(|error| Error::Unwritable(io::Error::other(error)))?;
    if status != RulesetStatus::FullyEnforced {
        let reason = "this kernel cannot protect the files that are already there";
        return Err(Error::Unwritable(io::Error::other(reason)));
    }
    Ok(Importer {
        source,
        shelf: Shelf::open(&opening.library, LAST_IMPORT_ENDS_WITHIN)?,
    })
}

fn overlap(source: &Path, library: &Path) -> Result<bool> {
    let source = source.canonicalize().map_err(|_gone| Error::Disconnected)?;
    let library = library.canonicalize().map_err(Error::Unwritable)?;
    Ok(source.starts_with(&library) || library.starts_with(&source))
}

fn listen(mut input: impl Read + Send + 'static) -> (Receiver<Order>, Arc<AtomicBool>) {
    let (sender, orders) = unbounded();
    let is_cancelled = Arc::new(AtomicBool::new(false));
    let cancel = Arc::clone(&is_cancelled);
    thread::spawn(move || {
        while let Ok(Some(order)) = frame::read(&mut input) {
            let is_cancel = order == Order::Cancel;
            cancel.store(is_cancel, Ordering::Relaxed);
            if !is_cancel && sender.send(order).is_err() {
                return;
            }
        }
        cancel.store(true, Ordering::Relaxed);
    });
    (orders, is_cancelled)
}

struct Reporter<'a, W> {
    orders: &'a Receiver<Order>,
    output: &'a mut W,
    is_cancelled: &'a AtomicBool,
    last: Instant,
}

impl<W: Write> Reporter<'_, W> {
    fn progress(&mut self, amount: u64) -> Result<()> {
        if self.is_cancelled.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        if self.last.elapsed() >= PROGRESS_EVERY {
            self.last = Instant::now();
            return frame::write(self.output, &Report::Progress(amount))
                .map_err(|_lost| Error::Cancelled);
        }
        Ok(())
    }
}

impl<W: Write> Reporter<'_, W> {
    fn preview(&mut self, source: &mut dyn Source) -> Result<()> {
        while let Ok(order) = self.orders.try_recv() {
            let Order::Preview(file, extent) = order else {
                return Err(Error::Cancelled);
            };
            let mut end = None;
            let excerpt = source.preview(&file, extent).map_err(|error| {
                let failure = Failure::from(&error);
                end = Some(error).filter(Error::ends_the_import);
                failure
            });
            frame::write(self.output, &Report::Previewed(excerpt))
                .map_err(|_lost| Error::Cancelled)?;
            if let Some(error) = end {
                return Err(error);
            }
        }
        Ok(())
    }
}

pub(crate) struct Importer {
    pub(crate) source: Box<dyn Source>,
    pub(crate) shelf: Shelf,
}

impl Importer {
    pub(crate) fn serve(
        mut self,
        input: impl Read + Send + 'static,
        mut output: impl Write,
    ) -> io::Result<()> {
        let (orders, is_cancelled) = listen(input);
        while let Ok(order) = orders.recv() {
            let mut reporter = Reporter {
                orders: &orders,
                output: &mut output,
                is_cancelled: &is_cancelled,
                last: Instant::now(),
            };
            let report = self
                .obey(order, &mut reporter)
                .unwrap_or_else(|error| Report::Failed(self.explain(&error)));
            frame::write(&mut output, &report)?;
        }
        self.shelf.discard().map_err(io::Error::other)
    }

    fn explain(&self, error: &Error) -> Failure {
        if matches!(error, Error::Unresponsive) && !self.source.is_connected() {
            return Failure::Disconnected;
        }
        Failure::from(error)
    }

    fn obey(&mut self, order: Order, reporter: &mut Reporter<impl Write>) -> Result<Report> {
        match order {
            Order::Reach => self.source.reach().map(Report::Reached),
            Order::List(scanned) => self
                .source
                .list(&scanned, &mut |found| reporter.progress(found))
                .map(Report::Listed),
            Order::Folders(parent) => self
                .source
                .folders(&parent, &mut |found| reporter.progress(found))
                .map(Report::Folders),
            Order::Compare(files) => self.compare(&files, reporter),
            Order::Preview(file, extent) => {
                let excerpt = self.source.preview(&file, extent);
                Ok(Report::Previewed(
                    excerpt.map_err(|error| self.explain(&error)),
                ))
            }
            Order::Fetch(files) => {
                let fetched = self.fetch(&files, reporter);
                if fetched.is_err() {
                    self.shelf.discard()?;
                }
                fetched.map(Report::Fetched)
            }
            Order::Place { files, folder } => {
                let placed = self.shelf.place(&files, &folder);
                self.shelf.discard()?;
                placed.map(Report::Placed)
            }
            Order::Cancel => Err(Error::Cancelled),
        }
    }

    fn compare(
        &mut self,
        files: &[SourceFile],
        reporter: &mut Reporter<impl Write>,
    ) -> Result<Report> {
        let mut fingerprints = Vec::with_capacity(files.len());
        for (done, file) in (1..).zip(files) {
            fingerprints.push(match self.source.fingerprint(file) {
                Ok(fingerprint) => Some(fingerprint),
                Err(error) if error.ends_the_import() => return Err(error),
                Err(_unreadable) => None,
            });
            reporter.progress(done)?;
        }
        Ok(Report::Compared(fingerprints))
    }

    fn fetch(
        &mut self,
        files: &[SourceFile],
        reporter: &mut Reporter<impl Write>,
    ) -> Result<Vec<PathBuf>> {
        self.shelf.discard()?;
        let mut before = 0;
        let mut fetched = Vec::with_capacity(files.len());
        for file in files {
            let path = self
                .shelf
                .fetch(self.source.as_mut(), file, &mut |received, source| {
                    reporter.progress(before + received)?;
                    source.map_or(Ok(()), |source| reporter.preview(source))
                })?;
            fetched.push(path);
            before += file.bytes;
        }
        Ok(fetched)
    }
}

type OnProgress<'a> = dyn FnMut(u64) -> ControlFlow<()> + 'a;
type Answer<T> = std::result::Result<T, Failure>;

pub trait Previews {
    fn next(&mut self) -> Option<(SourceFile, Extent)>;
    fn show(&mut self, excerpt: Answer<Excerpt>);
}

pub struct Remote<R, W> {
    reports: R,
    orders: W,
}

impl<R: Read, W: Write> Remote<R, W> {
    pub(crate) const fn new(reports: R, orders: W) -> Self {
        Self { reports, orders }
    }

    pub fn open(reports: R, orders: W, opening: &Opening) -> Answer<Self> {
        let mut remote = Self::new(reports, orders);
        frame::write(&mut remote.orders, opening).map_err(|error| stopped(&error))?;
        let Report::Opened = remote.answer(&mut |_| ControlFlow::Continue(()))? else {
            return Err(unexpected());
        };
        Ok(remote)
    }

    pub fn reach(
        &mut self,
        on_obstacle: &mut dyn FnMut(Obstacle) -> ControlFlow<()>,
    ) -> Answer<()> {
        loop {
            let on_progress = &mut |_| ControlFlow::Continue(());
            let Report::Reached(obstacle) = self.ask(&Order::Reach, on_progress)? else {
                return Err(unexpected());
            };
            let Some(obstacle) = obstacle else {
                return Ok(());
            };
            if on_obstacle(obstacle).is_break() {
                return Err(Failure::Cancelled);
            }
            thread::sleep(ASK_AGAIN_AFTER);
        }
    }

    pub fn preview(&mut self, file: SourceFile, extent: Extent) -> Answer<Excerpt> {
        let order = Order::Preview(file, extent);
        let Report::Previewed(excerpt) = self.ask(&order, &mut |_| ControlFlow::Continue(()))?
        else {
            return Err(unexpected());
        };
        excerpt
    }

    pub fn list(&mut self, scanned: Scanned, on_progress: &mut OnProgress) -> Answer<Listing> {
        let Report::Listed(listing) = self.ask(&Order::List(scanned), on_progress)? else {
            return Err(unexpected());
        };
        Ok(listing)
    }

    pub fn folders(
        &mut self,
        parent: PathBuf,
        on_progress: &mut OnProgress,
    ) -> Answer<Vec<PathBuf>> {
        let Report::Folders(folders) = self.ask(&Order::Folders(parent), on_progress)? else {
            return Err(unexpected());
        };
        Ok(folders)
    }

    pub fn compare(
        &mut self,
        files: Vec<SourceFile>,
        on_progress: &mut OnProgress,
    ) -> Answer<Vec<Option<Fingerprint>>> {
        let Report::Compared(fingerprints) = self.ask(&Order::Compare(files), on_progress)? else {
            return Err(unexpected());
        };
        Ok(fingerprints)
    }

    pub fn fetch(
        &mut self,
        files: Vec<SourceFile>,
        on_progress: &mut OnProgress,
        previews: &mut dyn Previews,
    ) -> Answer<Vec<PathBuf>> {
        self.send(&Order::Fetch(files))?;
        let mut fetched = None;
        let mut is_cancelled = false;
        let mut asked = 0;
        loop {
            match self.receive()? {
                Report::Progress(bytes) => {
                    if is_cancelled {
                        continue;
                    }
                    if on_progress(bytes).is_break() {
                        is_cancelled = true;
                        self.send(&Order::Cancel)?;
                        continue;
                    }
                    while let Some((file, extent)) = previews.next() {
                        self.send(&Order::Preview(file, extent))?;
                        asked += 1;
                    }
                }
                Report::Previewed(excerpt) => {
                    previews.show(excerpt);
                    asked -= 1;
                }
                Report::Fetched(files) => fetched = Some(Ok(files)),
                Report::Failed(failure @ (Failure::Cancelled | Failure::Skipped(_))) => {
                    fetched = Some(Err(failure));
                }
                Report::Failed(failure) => return Err(failure),
                Report::Reached(_)
                | Report::Opened
                | Report::Listed(_)
                | Report::Folders(_)
                | Report::Compared(_)
                | Report::Placed(_) => return Err(unexpected()),
            }
            if asked == 0
                && let Some(fetched) = fetched.take()
            {
                return fetched;
            }
        }
    }

    pub fn place(&mut self, files: Vec<Placing>, folder: PathBuf) -> Answer<Vec<PathBuf>> {
        let Report::Placed(places) = self.ask(&Order::Place { files, folder }, &mut |_| {
            ControlFlow::Continue(())
        })?
        else {
            return Err(unexpected());
        };
        Ok(places)
    }

    fn ask(&mut self, order: &Order, on_progress: &mut OnProgress) -> Answer<Report> {
        self.send(order)?;
        self.answer(on_progress)
    }

    fn send(&mut self, order: &Order) -> Answer<()> {
        frame::write(&mut self.orders, order).map_err(|error| stopped(&error))
    }

    fn receive(&mut self) -> Answer<Report> {
        frame::read(&mut self.reports)
            .and_then(|report| report.ok_or_else(|| io::ErrorKind::UnexpectedEof.into()))
            .map_err(|error| stopped(&error))
    }

    fn answer(&mut self, on_progress: &mut OnProgress) -> Answer<Report> {
        let mut is_cancelled = false;
        loop {
            match self.receive()? {
                Report::Progress(amount) => {
                    if on_progress(amount).is_break() && !is_cancelled {
                        is_cancelled = true;
                        self.send(&Order::Cancel)?;
                    }
                }
                Report::Failed(failure) => return Err(failure),
                report @ (Report::Reached(_)
                | Report::Opened
                | Report::Listed(_)
                | Report::Folders(_)
                | Report::Compared(_)
                | Report::Previewed(_)
                | Report::Fetched(_)
                | Report::Placed(_)) => return Ok(report),
            }
        }
    }
}

fn stopped(error: &io::Error) -> Failure {
    Failure::unexpected(format!("the import process stopped: {error}"))
}

fn unexpected() -> Failure {
    stopped(&io::Error::other("it gave an answer to another question"))
}
