use std::env;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};

const RUNNING_PROGRAM: &str = "/proc/self/exe";

pub(crate) fn helper(role: &str) -> Command {
    let mut command = Command::new(RUNNING_PROGRAM);
    command
        .arg0(env::args_os().next().unwrap_or_default())
        .arg(role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(blikk_log::for_helpers());
    command
}

pub(crate) struct Launch {
    command: Command,
    launched: Sender<io::Result<Child>>,
}

impl Launch {
    pub(crate) fn perform(mut self) {
        drop(self.launched.send(self.command.spawn()));
    }
}

pub(crate) struct Launcher(Sender<Launch>);

impl Launcher {
    pub(crate) fn new() -> (Self, Receiver<Launch>) {
        let (launches, pending) = unbounded();
        (Self(launches), pending)
    }

    pub(crate) fn start(&self, command: Command) -> io::Result<Child> {
        let (launched, child) = bounded(1);
        self.0
            .send(Launch { command, launched })
            .map_err(io::Error::other)?;
        child.recv().map_err(io::Error::other)?
    }
}
