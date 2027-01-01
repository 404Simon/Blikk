use std::env;
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::Duration;

use blikk_core::frame;
use crossbeam_channel::{Receiver, Sender, after, bounded, never, select_biased, unbounded};

use crate::worker::{self, Outcome, Task};

const IDLE: Duration = Duration::from_secs(3);
const FREE_LARGE_BUFFERS: &str =
    "glibc.malloc.mmap_threshold=262144:glibc.malloc.trim_threshold=1048576";
const MOST_WORKERS: usize = 8;

#[derive(Clone)]
struct Setup {
    program: PathBuf,
    cache: PathBuf,
}

struct Order {
    index: usize,
    task: Task,
    outcomes: Sender<(usize, Outcome)>,
}

pub(crate) struct Pool {
    size: usize,
    urgent: Sender<Order>,
    steady: Sender<Order>,
}

impl Pool {
    pub(crate) fn start(cache: &Path) -> io::Result<Self> {
        let setup = Setup {
            program: env::current_exe()?,
            cache: cache.to_owned(),
        };
        let size = thread::available_parallelism()?
            .get()
            .div_ceil(2)
            .min(MOST_WORKERS);
        let (urgent, urgent_orders) = unbounded();
        let (steady, steady_orders) = unbounded();
        for _ in 0..size {
            let setup = setup.clone();
            let urgent_orders = urgent_orders.clone();
            let steady_orders = steady_orders.clone();
            thread::spawn(move || attend(&setup, &urgent_orders, &steady_orders));
        }
        Ok(Self {
            size,
            urgent,
            steady,
        })
    }

    pub(crate) const fn size(&self) -> usize {
        self.size
    }

    pub(crate) fn run(&self, task: Task) -> Outcome {
        let (outcomes, outcome) = bounded(1);
        let order = Order {
            index: 0,
            task,
            outcomes,
        };
        drop(self.urgent.send(order));
        outcome.recv().map_or_else(
            |error| Outcome::Failed(error.to_string()),
            |(_, outcome)| outcome,
        )
    }

    pub(crate) fn run_all(&self, tasks: impl IntoIterator<Item = Task>) -> Vec<Outcome> {
        let (outcomes, finished) = unbounded();
        for (index, task) in tasks.into_iter().enumerate() {
            let order = Order {
                index,
                task,
                outcomes: outcomes.clone(),
            };
            drop(self.steady.send(order));
        }
        drop(outcomes);
        let mut finished: Vec<_> = finished.iter().collect();
        finished.sort_by_key(|(index, _)| *index);
        finished.into_iter().map(|(_, outcome)| outcome).collect()
    }
}

fn attend(setup: &Setup, urgent: &Receiver<Order>, steady: &Receiver<Order>) {
    let mut worker = None;
    loop {
        let idle = if worker.is_some() {
            after(IDLE)
        } else {
            never()
        };
        let order = select_biased! {
            recv(urgent) -> order => order,
            recv(steady) -> order => order,
            recv(idle) -> _ => {
                worker = None;
                continue;
            }
        };
        let Ok(Order {
            index,
            task,
            outcomes,
        }) = order
        else {
            return;
        };
        let outcome = match perform(&mut worker, setup, &task) {
            Ok(outcome) => outcome,
            Err(error) => {
                tracing::warn!("a worker failed at {task:?}: {error}");
                worker = None;
                Outcome::Failed(error.to_string())
            }
        };
        drop(outcomes.send((index, outcome)));
    }
}

fn perform(worker: &mut Option<Worker>, setup: &Setup, task: &Task) -> io::Result<Outcome> {
    let worker = match worker {
        Some(worker) => worker,
        None => worker.insert(Worker::start(setup)?),
    };
    frame::write(&mut worker.tasks, task)?;
    frame::read(&mut worker.outcomes)?
        .ok_or_else(|| io::Error::other("the worker stopped during a task"))
}

struct Worker {
    process: Child,
    tasks: BufWriter<ChildStdin>,
    outcomes: BufReader<ChildStdout>,
}

impl Worker {
    fn start(setup: &Setup) -> io::Result<Self> {
        let mut process = Command::new(&setup.program)
            .arg(worker::COMMAND)
            .env("XDG_CACHE_HOME", &setup.cache)
            .env("GLIBC_TUNABLES", FREE_LARGE_BUFFERS)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let missing = || io::Error::other("the worker has no pipe");
        Ok(Self {
            tasks: BufWriter::new(process.stdin.take().ok_or_else(missing)?),
            outcomes: BufReader::new(process.stdout.take().ok_or_else(missing)?),
            process,
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Err(error) = self.process.kill().and_then(|()| self.process.wait()) {
            tracing::warn!("could not stop a worker: {error}");
        }
    }
}
