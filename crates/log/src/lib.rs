mod limit;
mod rolling;

use std::env;
use std::io::{self, BufRead, BufReader, IsTerminal, PipeReader, PipeWriter, Read, Write};
use std::panic;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use limit::Limit;
use rolling::Rolling;

const DETAIL: &str = "BLIKK_LOG";
const REPEAT_AFTER: Duration = Duration::from_hours(1);
const USUAL_DETAIL: &str = "warn,blikk=info";
const LONGEST_LINE: u64 = 16 * 1024;

static LOG: OnceLock<Mutex<Rolling>> = OnceLock::new();
static HELPERS: OnceLock<Option<PipeWriter>> = OnceLock::new();

pub fn to_file(path: &Path) {
    if env::var_os(DETAIL).is_some() {
        return to_stderr();
    }
    match Rolling::open(path.to_owned()) {
        Ok(log) => start(Shared(LOG.get_or_init(|| Mutex::new(log)))),
        Err(error) => {
            to_stderr();
            tracing::warn!("could not open the log {}: {error}", path.display());
        }
    }
}

pub fn to_stderr() {
    start(io::stderr);
}

pub fn for_helpers() -> Stdio {
    let Some(log) = LOG.get() else {
        return Stdio::inherit();
    };
    HELPERS
        .get_or_init(|| {
            let (lines, helpers) = io::pipe().ok()?;
            thread::spawn(move || gather(lines, &mut Shared(log)));
            Some(helpers)
        })
        .as_ref()
        .and_then(|helpers| helpers.try_clone().ok())
        .map_or_else(Stdio::null, Stdio::from)
}

fn gather(lines: PipeReader, log: &mut impl Write) {
    let mut lines = BufReader::new(lines);
    let mut line = Vec::new();
    while let Ok(1..) = lines
        .by_ref()
        .take(LONGEST_LINE)
        .read_until(b'\n', &mut line)
    {
        drop(log.write_all(&line));
        line.clear();
    }
}

fn start(writer: impl for<'a> MakeWriter<'a> + Send + Sync + 'static) {
    let detail = EnvFilter::try_from_env(DETAIL).unwrap_or_else(|_| EnvFilter::new(USUAL_DETAIL));
    tracing_subscriber::fmt()
        .with_env_filter(detail)
        .with_span_events(FmtSpan::CLOSE)
        .with_ansi(LOG.get().is_none() && io::stderr().is_terminal())
        .with_writer(writer)
        .log_internal_errors(false)
        .finish()
        .with(env::var_os(DETAIL).is_none().then(Limit::default))
        .init();
    let usual = panic::take_hook();
    panic::set_hook(Box::new(move |crash| {
        let thread = thread::current();
        let name = thread.name().unwrap_or("without a name");
        let crash_line = crash.to_string().replace('\n', " ");
        tracing::error!("the thread {name} {crash_line}");
        if LOG.get().is_some() {
            usual(crash);
        }
    }));
}

#[derive(Clone, Copy)]
struct Shared(&'static Mutex<Rolling>);

impl<'a> MakeWriter<'a> for Shared {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        *self
    }
}

impl Write for Shared {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        lock(self.0).write(line)
    }

    fn flush(&mut self) -> io::Result<()> {
        lock(self.0).flush()
    }
}

fn lock(log: &Mutex<Rolling>) -> MutexGuard<'_, Rolling> {
    log.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
pub struct Repeated(Option<(String, Instant)>);

impl Repeated {
    pub fn warn(&mut self, message: String) {
        let is_known = self
            .0
            .as_ref()
            .is_some_and(|(known, at)| *known == message && at.elapsed() < REPEAT_AFTER);
        if !is_known {
            tracing::warn!("{message}");
            self.0 = Some((message, Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_helpers_are_gathered_even_when_the_log_fails() {
        struct Failing(Vec<String>);

        impl Write for Failing {
            fn write(&mut self, line: &[u8]) -> io::Result<usize> {
                self.0.push(String::from_utf8_lossy(line).into_owned());
                Err(io::ErrorKind::StorageFull.into())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let (lines, mut helper) = io::pipe().unwrap();
        helper.write_all(b"one\ntwo\n").unwrap();
        drop(helper);
        let mut log = Failing(Vec::new());
        gather(lines, &mut log);
        assert_eq!(log.0, ["one\n", "two\n"]);
    }
}
