use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use zbus::fdo::ObjectManager;
use zbus::object_server::SignalEmitter;
use zbus::{Connection, OwnedVariant, connection, interface};

use crate::bench::Bench;

const ROOT: &str = "/org/freedesktop/UDisks2";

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

pub(crate) struct Computer {
    connection: Connection,
    sender: Sender<&'static str>,
    pub(crate) mounted: Receiver<&'static str>,
    _bus: Bus,
}

impl Computer {
    pub(crate) fn start(bench: &Bench) -> Self {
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
            sender,
            mounted,
            _bus: bus,
        }
    }

    pub(crate) fn plug(
        &self,
        volume: &'static str,
        label: &'static str,
        is_system: bool,
        folder: &Path,
    ) {
        let path = format!("{ROOT}/block_devices/{volume}");
        let block = Block {
            volume,
            label,
            is_system,
        };
        let filesystem = Filesystem {
            volume,
            folder: folder.to_owned(),
            is_mounted: false,
            mounted: self.sender.clone(),
        };
        let server = self.connection.object_server();
        zbus::block_on(async {
            server.at(path.as_str(), block).await.unwrap();
            server.at(path.as_str(), filesystem).await.unwrap();
        });
    }

    pub(crate) fn unplug(&self, volume: &str) {
        let path = format!("{ROOT}/block_devices/{volume}");
        let server = self.connection.object_server();
        zbus::block_on(async {
            let is_gone = server.remove::<Block, _>(path.as_str()).await.unwrap();
            assert!(!is_gone);
            assert!(server.remove::<Filesystem, _>(path.as_str()).await.unwrap());
        });
    }
}
