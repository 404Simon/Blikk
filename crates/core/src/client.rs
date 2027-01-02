use std::collections::HashMap;
use std::io::{self, BufReader};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::frame;
use crate::paths::Paths;
use crate::problem::Problem;
use crate::protocol::{Envelope, Event, Frame, Hello, Request, Response, VERSION};

const START_TIMEOUT: Duration = Duration::from_secs(5);
const START_POLL: Duration = Duration::from_millis(5);

pub type Answer = Result<Response, Problem>;
type Callback = Box<dyn FnOnce(Answer) + Send>;
type Waiting = Arc<Mutex<HashMap<u64, Callback>>>;

pub trait Listener: Send + 'static {
    fn on_event(&mut self, event: Event);
    fn on_lost(&mut self);
}

pub struct Client {
    stream: Mutex<UnixStream>,
    waiting: Waiting,
    next_id: AtomicU64,
}

impl Client {
    pub fn connect(paths: &Paths, listener: impl Listener) -> io::Result<Self> {
        Self::over(UnixStream::connect(paths.socket())?, listener)
    }

    pub fn connect_or_start(
        paths: &Paths,
        program: &Path,
        listener: impl Listener,
    ) -> io::Result<Self> {
        let stream = match UnixStream::connect(paths.socket()) {
            Ok(stream) => stream,
            Err(_) => start(paths, program)?,
        };
        Self::over(stream, listener)
    }

    pub fn over(stream: UnixStream, mut listener: impl Listener) -> io::Result<Self> {
        let hello = Hello {
            version: VERSION.to_owned(),
        };
        frame::write(&mut &stream, &hello)?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let waiting = Waiting::default();
        let replies = Arc::clone(&waiting);
        thread::spawn(move || {
            while let Ok(Some(frame)) = frame::read(&mut reader) {
                match frame {
                    Frame::Event(event) => listener.on_event(event),
                    Frame::Reply { id, answer } => {
                        let callback = lock(&replies).remove(&id);
                        if let Some(callback) = callback {
                            callback(answer);
                        }
                    }
                }
            }
            let unanswered: Vec<_> = lock(&replies).drain().collect();
            for (_, callback) in unanswered {
                callback(Err(Problem::NoService));
            }
            listener.on_lost();
        });
        Ok(Self {
            stream: Mutex::new(stream),
            waiting,
            next_id: AtomicU64::new(0),
        })
    }

    pub fn send(&self, request: Request, on_answer: impl FnOnce(Answer) + Send + 'static) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        lock(&self.waiting).insert(id, Box::new(on_answer));
        let written = frame::write(&mut *lock(&self.stream), &Envelope { id, request });
        if written.is_err() {
            let callback = lock(&self.waiting).remove(&id);
            if let Some(callback) = callback {
                callback(Err(Problem::NoService));
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        drop(lock(&self.stream).shutdown(Shutdown::Both));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn start(paths: &Paths, program: &Path) -> io::Result<UnixStream> {
    let mut daemon = Command::new(program)
        .arg("daemon")
        .stdin(Stdio::null())
        .spawn()?;
    thread::spawn(move || daemon.wait());
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match UnixStream::connect(paths.socket()) {
            Err(_) if Instant::now() < deadline => thread::sleep(START_POLL),
            result => return result,
        }
    }
}
