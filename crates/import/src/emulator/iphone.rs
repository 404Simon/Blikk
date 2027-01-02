mod files;
mod lockdown;
mod muxer;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use rustls::pki_types::CertificateDer;

pub const NAME: &str = "Anna’s iPhone";
pub const UDID: &str = "00008110-000A1C2E3F40801E";
const FIRST_SERVICE: u16 = 50_000;
const LONGEST_READ: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Asked,
    Given,
    Denied,
}

pub struct Iphone {
    shared: Arc<Shared>,
    socket: PathBuf,
    server: Option<JoinHandle<()>>,
}

struct Shared {
    storage: PathBuf,
    phone: Mutex<Phone>,
    longest_read: AtomicU64,
    is_stopped: AtomicBool,
    has_been_changed: AtomicBool,
    opened_files: AtomicUsize,
}

struct Phone {
    device: Option<u32>,
    last_device: u32,
    is_locked: bool,
    trust: Trust,
    hosts: HashMap<String, Vec<CertificateDer<'static>>>,
    services: HashSet<u16>,
    last_service: u16,
    records: HashMap<String, Vec<u8>>,
    listeners: Vec<UnixStream>,
    clients: Vec<UnixStream>,
    connections: Vec<UnixStream>,
}

impl Shared {
    fn phone(&self) -> MutexGuard<'_, Phone> {
        self.phone.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Iphone {
    #[expect(
        clippy::disallowed_methods,
        reason = "this removes the socket of an earlier emulator, not a photo"
    )]
    pub fn start(socket: &Path, storage: &Path) -> io::Result<Self> {
        if let Err(error) = fs::remove_file(socket)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
        let listener = UnixListener::bind(socket)?;
        let shared = Arc::new(Shared {
            storage: storage.to_owned(),
            phone: Mutex::new(Phone {
                device: Some(1),
                last_device: 1,
                is_locked: false,
                trust: Trust::Asked,
                hosts: HashMap::new(),
                services: HashSet::new(),
                last_service: FIRST_SERVICE,
                records: HashMap::new(),
                listeners: Vec::new(),
                clients: Vec::new(),
                connections: Vec::new(),
            }),
            longest_read: AtomicU64::new(LONGEST_READ),
            is_stopped: AtomicBool::new(false),
            has_been_changed: AtomicBool::new(false),
            opened_files: AtomicUsize::new(0),
        });
        let served = Arc::clone(&shared);
        Ok(Self {
            shared,
            socket: socket.to_owned(),
            server: Some(thread::spawn(move || accept(&listener, &served))),
        })
    }

    pub fn plug_in(&self) {
        let mut phone = self.shared.phone();
        phone.last_device += 1;
        let device = phone.last_device;
        phone.device = Some(device);
        phone.tell(&muxer::attached(device, UDID));
    }

    pub fn plug_in_another(&self, udid: &str) {
        let mut phone = self.shared.phone();
        phone.last_device += 1;
        let device = phone.last_device;
        phone.tell(&muxer::attached(device, udid));
    }

    pub fn unplug(&self) {
        let mut phone = self.shared.phone();
        if let Some(device) = phone.device.take() {
            phone.tell(&muxer::detached(device));
        }
        hang_up(&mut phone.connections);
    }

    pub fn answer(&self, trust: Trust) {
        self.shared.phone().trust = trust;
    }

    pub fn lock(&self, is_locked: bool) {
        self.shared.phone().is_locked = is_locked;
    }

    pub fn forget_hosts(&self) {
        self.shared.phone().hosts.clear();
    }

    pub fn read_at_most(&self, bytes: u64) {
        self.shared.longest_read.store(bytes, Ordering::Relaxed);
    }

    pub fn opened_files(&self) -> usize {
        self.shared.opened_files.load(Ordering::Relaxed)
    }

    pub fn has_been_changed(&self) -> bool {
        self.shared.has_been_changed.load(Ordering::Relaxed)
    }
}

impl Drop for Iphone {
    fn drop(&mut self) {
        self.shared.is_stopped.store(true, Ordering::Relaxed);
        drop(UnixStream::connect(&self.socket));
        if let Some(server) = self.server.take() {
            drop(server.join());
        }
        let mut phone = self.shared.phone();
        hang_up(&mut phone.connections);
        hang_up(&mut phone.clients);
    }
}

fn hang_up(sockets: &mut Vec<UnixStream>) {
    for socket in sockets.drain(..) {
        drop(socket.shutdown(Shutdown::Both));
    }
}

fn accept(server: &UnixListener, shared: &Arc<Shared>) {
    while let Ok((client, _)) = server.accept() {
        if shared.is_stopped.load(Ordering::Relaxed) {
            return;
        }
        shared.phone().clients.extend(client.try_clone());
        let shared = Arc::clone(shared);
        thread::spawn(move || muxer::serve(client, &shared));
    }
}
