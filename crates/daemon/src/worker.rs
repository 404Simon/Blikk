use std::ffi::CStr;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::process;
use std::time::Duration;

use blikk_core::frame;
use blikk_core::item::Inspection;
use crossbeam_channel::{Receiver, RecvTimeoutError, unbounded};
use serde::{Deserialize, Serialize};

pub(crate) const COMMAND: &str = "worker";
const LONGEST_TASK: Duration = Duration::from_secs(120);
const NAME: &CStr = c"blikk-worker";
const NICENESS: i32 = 10;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Task {
    Inspect(#[serde(with = "blikk_core::raw")] PathBuf),
    Draw {
        #[serde(with = "blikk_core::raw")]
        file: PathBuf,
        #[serde(with = "blikk_core::raw")]
        target: PathBuf,
    },
    DrawFromBeginning {
        #[serde(with = "blikk_core::raw")]
        file: PathBuf,
        #[serde(with = "blikk_core::raw")]
        target: PathBuf,
    },
    DrawFromSmaller {
        #[serde(with = "blikk_core::raw")]
        file: PathBuf,
        #[serde(with = "blikk_core::raw")]
        target: PathBuf,
    },
    Convert {
        #[serde(with = "blikk_core::raw")]
        file: PathBuf,
        #[serde(with = "blikk_core::raw")]
        target: PathBuf,
    },
    ExtractMotion {
        #[serde(with = "blikk_core::raw")]
        file: PathBuf,
        start: u64,
        #[serde(with = "blikk_core::raw")]
        target: PathBuf,
    },
}

impl Task {
    pub(crate) fn file(&self) -> &Path {
        match self {
            Self::Inspect(file)
            | Self::Draw { file, .. }
            | Self::DrawFromBeginning { file, .. }
            | Self::DrawFromSmaller { file, .. }
            | Self::Convert { file, .. }
            | Self::ExtractMotion { file, .. } => file,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Outcome {
    Inspected(Inspection),
    Written,
    Failed(String),
    MissingCodec,
}

impl From<blikk_media::Error> for Outcome {
    fn from(error: blikk_media::Error) -> Self {
        if matches!(error, blikk_media::Error::MissingCodec) {
            Self::MissingCodec
        } else {
            Self::Failed(error.to_string())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Beat {
    Started,
    Finished,
}

pub(crate) fn run() -> io::Result<()> {
    rustix::thread::set_name(NAME)?;
    rustix::process::nice(NICENESS)?;
    let (beats, heard) = unbounded();
    std::thread::spawn(move || abort_when_stuck(&heard));
    let mut tasks = io::stdin().lock();
    let mut outcomes = BufWriter::new(io::stdout().lock());
    while let Some(task) = frame::read(&mut tasks)? {
        beats.send(Beat::Started).map_err(io::Error::other)?;
        let outcome = perform(task);
        beats.send(Beat::Finished).map_err(io::Error::other)?;
        frame::write(&mut outcomes, &outcome)?;
    }
    Ok(())
}

fn abort_when_stuck(beats: &Receiver<Beat>) {
    while let Ok(beat) = beats.recv() {
        if matches!(beat, Beat::Started)
            && beats.recv_timeout(LONGEST_TASK) == Err(RecvTimeoutError::Timeout)
        {
            process::abort();
        }
    }
}

fn perform(task: Task) -> Outcome {
    let written = match task {
        Task::Inspect(file) => {
            return match blikk_media::inspect(&file) {
                Ok(inspection) => Outcome::Inspected(inspection),
                Err(error) => Outcome::Failed(error.to_string()),
            };
        }
        Task::Draw { file, target } => blikk_media::draw_thumbnail(&file, &target),
        Task::DrawFromBeginning { file, target } => {
            blikk_media::draw_from_beginning(&file, &target)
        }
        Task::DrawFromSmaller { file, target } => blikk_media::draw_from_smaller(&file, &target),
        Task::Convert { file, target } => blikk_media::convert(&file, &target),
        Task::ExtractMotion {
            file,
            start,
            target,
        } => blikk_media::extract_motion(&file, start, &target),
    };
    match written {
        Ok(()) => Outcome::Written,
        Err(error) => error.into(),
    }
}
