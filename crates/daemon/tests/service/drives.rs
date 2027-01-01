use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use blikk_core::item::{Drive, Place};
use blikk_core::protocol::{Request, Response};
use blikk_library::store::Store;
use zbus::fdo::ObjectManager;
use zbus::object_server::SignalEmitter;
use zbus::{Connection, OwnedVariant, connection, interface};

use crate::bench::Bench;

const ROOT: &str = "/org/freedesktop/UDisks2";
const MOUNTED_WITHIN: Duration = Duration::from_secs(10);

struct Block {
    volume: &'static str,
    label: &'static str,
    is_system: bool,
}

#[interface(name = "org.freedesktop.UDisks2.Block")]
impl Block {
    #[zbus(property, name = "IdUUID")]
    fn id_uuid(&self) -> &str {
        self.volume
    }

    #[zbus(property)]
    fn id_label(&self) -> &str {
        self.label
    }

    #[zbus(property)]
    fn hint_system(&self) -> bool {
        self.is_system
    }
}

struct Filesystem {
    volume: &'static str,
    folder: PathBuf,
    is_mounted: bool,
    mounted: Sender<&'static str>,
}

#[interface(name = "org.freedesktop.UDisks2.Filesystem")]
impl Filesystem {
    async fn mount(
        &mut self,
        options: HashMap<String, OwnedVariant>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<String> {
        assert!(options.contains_key("auth.no_user_interaction"));
        self.is_mounted = true;
        self.mounted.send(self.volume).unwrap();
        self.mount_points_changed(&emitter).await?;
        Ok(self.folder.display().to_string())
    }

    #[zbus(property)]
    fn mount_points(&self) -> Vec<Vec<u8>> {
        let point = format!("{}\0", self.folder.display()).into_bytes();
        self.is_mounted.then_some(point).into_iter().collect()
    }
}

struct Bus(Child);

impl Drop for Bus {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

struct Computer {
    connection: Connection,
    folder: PathBuf,
    sender: Sender<&'static str>,
    mounted: Receiver<&'static str>,
    _bus: Bus,
}

impl Computer {
    fn start(bench: &Bench) -> Self {
        let socket = bench.bus();
        let address = format!("unix:path={}", socket.display());
        let bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile"])
            .arg(format!("--address={address}"))
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let bus = Bus(bus);
        while !socket.exists() {
            thread::sleep(Duration::from_millis(2));
        }
        let connection = zbus::block_on(async {
            connection::Builder::address(address.as_str())
                .serve_at(ROOT, ObjectManager)
                .name("org.freedesktop.UDisks2")
                .build()
                .await
                .unwrap()
        });
        let (sender, mounted) = channel();
        Self {
            connection,
            folder: bench.pictures(),
            sender,
            mounted,
            _bus: bus,
        }
    }

    fn plug(&self, volume: &'static str, label: &'static str, is_system: bool) {
        let path = format!("{ROOT}/block_devices/{volume}");
        let block = Block {
            volume,
            label,
            is_system,
        };
        let filesystem = Filesystem {
            volume,
            folder: self.folder.clone(),
            is_mounted: false,
            mounted: self.sender.clone(),
        };
        let server = self.connection.object_server();
        zbus::block_on(async {
            server.at(path.as_str(), block).await.unwrap();
            server.at(path.as_str(), filesystem).await.unwrap();
        });
    }

    fn unplug(&self, volume: &str) {
        let path = format!("{ROOT}/block_devices/{volume}");
        let server = self.connection.object_server();
        zbus::block_on(async {
            let is_gone = server.remove::<Block, _>(path.as_str()).await.unwrap();
            assert!(!is_gone);
            assert!(server.remove::<Filesystem, _>(path.as_str()).await.unwrap());
        });
    }
}

fn names(drives: &[Drive]) -> Vec<&str> {
    drives.iter().map(|drive| drive.name.as_str()).collect()
}

#[test]
fn a_known_drive_is_mounted_and_other_drives_are_left_alone() {
    let bench = Bench::prepare();
    let place = Place::Drive {
        volume: "known".to_owned(),
        folder: Path::new("DCIM").to_owned(),
    };
    Store::open(&bench.paths.index())
        .unwrap()
        .add_library("Trips", &place)
        .unwrap();
    let computer = Computer::start(&bench);
    computer.plug("other", "SANDISK", false);
    computer.plug("known", "TRIPS", false);
    let bench = bench.launch();

    let mut view = bench.view();
    view.wait_until("noticing the new drive", |view| {
        names(&view.new_drives) == ["SANDISK"]
    });
    assert_eq!(
        computer.mounted.recv_timeout(MOUNTED_WITHIN).unwrap(),
        "known"
    );
    assert!(computer.mounted.try_recv().is_err());
}

#[test]
fn a_new_drive_is_offered_opened_and_ignored_for_good() {
    let bench = Bench::prepare();
    let computer = Computer::start(&bench);
    let mut bench = bench.launch();
    let mut view = bench.view();

    computer.plug("internal", "WINDOWS", true);
    computer.plug("stick", "SANDISK", false);
    view.wait_until("noticing the drive", |view| {
        names(&view.new_drives) == ["SANDISK"]
    });
    let volume = view.new_drives[0].volume.clone();
    let opened = view.ask(Request::OpenDrive {
        volume: volume.clone(),
    });
    assert_eq!(opened, Ok(Response::DriveOpened(bench.pictures())));
    assert_eq!(computer.mounted.recv().unwrap(), "stick");

    computer.unplug("stick");
    view.wait_until("losing the drive", |view| view.new_drives.is_empty());
    let gone = view.ask(Request::OpenDrive {
        volume: volume.clone(),
    });
    assert_eq!(gone.unwrap_err(), "this drive is not connected");

    view.ask(Request::IgnoreDrive { volume }).unwrap();
    bench.kill_and_restart();
    let mut view = bench.view();
    computer.plug("stick", "SANDISK", false);
    computer.plug("card", "CANON", false);
    view.wait_until("noticing only the other drive", |view| {
        names(&view.new_drives) == ["CANON"]
    });
}
