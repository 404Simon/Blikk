use std::convert::Infallible;
use std::ffi::{CStr, OsStr};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::thread;
use std::time::Duration;

use blikk_core::import::Device;
use rustix::fs::inotify::{self, CreateFlags, Reader, WatchFlags};

use crate::phone::{Connected, OnChange};
use crate::process::Address;
use crate::source::Error;

use super::explain;
use super::lockdown::Lockdown;
use super::muxer::{Event, Muxer};

const STARTING: u32 = 40;
const PAUSE: Duration = Duration::from_millis(50);
const RESTART: Duration = Duration::from_secs(1);
const UNNAMED: &str = "iPhone";

pub fn watch(on_change: &mut OnChange) -> io::Result<Infallible> {
    watch_at(&Muxer::find()?, on_change)
}

pub(super) fn watch_at(muxer: &Muxer, on_change: &mut OnChange) -> io::Result<Infallible> {
    let socket = Socket::watch(muxer.socket())?;
    loop {
        while !has_started(muxer) {
            socket.wait_until_created()?;
        }
        let Err(error) = follow(muxer, on_change);
        on_change(&[]);
        if !matches!(explain(&error), Error::Disconnected) {
            return Err(error);
        }
        thread::sleep(RESTART);
    }
}

fn has_started(muxer: &Muxer) -> bool {
    for _ in 0..STARTING {
        match muxer.is_reachable() {
            Ok(()) => return true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
            Err(_starting) => thread::sleep(PAUSE),
        }
    }
    false
}

fn follow(muxer: &Muxer, on_change: &mut OnChange) -> io::Result<Infallible> {
    let mut connected = Vec::<(u32, Connected)>::new();
    let mut events = muxer.listen()?;
    loop {
        match events.next()? {
            Event::Arrived { udid, device } => {
                let name = Lockdown::connect(muxer, device)
                    .ok()
                    .and_then(|mut lockdown| lockdown.name());
                let phone = Connected {
                    device: Device::Iphone { udid: udid.clone() },
                    name: name.unwrap_or_else(|| UNNAMED.to_owned()),
                    address: Address::Iphone { udid, device },
                };
                connected.push((device, phone));
            }
            Event::Left { device } => connected.retain(|(other, _)| *other != device),
        }
        let phones: Vec<_> = connected.iter().map(|(_, phone)| phone.clone()).collect();
        on_change(&phones);
    }
}

struct Socket<'a> {
    name: &'a OsStr,
    folder: OwnedFd,
}

impl<'a> Socket<'a> {
    fn watch(path: &'a Path) -> io::Result<Self> {
        let not_a_file = || io::Error::from(io::ErrorKind::InvalidInput);
        let name = path.file_name().ok_or_else(not_a_file)?;
        let parent = path.parent().ok_or_else(not_a_file)?;
        let folder = inotify::init(CreateFlags::CLOEXEC)?;
        inotify::add_watch(&folder, parent, WatchFlags::CREATE | WatchFlags::MOVED_TO)?;
        Ok(Self { name, folder })
    }

    fn wait_until_created(&self) -> io::Result<()> {
        let mut events = [MaybeUninit::uninit(); 4096];
        let mut events = Reader::new(&self.folder, &mut events);
        loop {
            let event = events.next()?;
            if event.file_name().map(CStr::to_bytes) == Some(self.name.as_bytes()) {
                return Ok(());
            }
        }
    }
}
