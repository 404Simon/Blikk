use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, thread};

use futures_timer::Delay;
use mtp_rs::mtp::MtpDeviceInfo;
use mtp_rs::virtual_device::{
    VirtualDeviceConfig, VirtualStorageConfig, register_virtual_device, unregister_virtual_device,
};

use crate::source::Result;

pub const PHONE: &str = "BLIKK_EMULATED_PHONE";
pub const SILENT: &str = "silent";
const POLL: Duration = Duration::from_millis(20);
const MISSED_AFTER: Duration = Duration::from_millis(700);
const NOTICED_WITHIN: Duration = Duration::from_millis(1);
const CAPACITY: u64 = 1 << 40;

fn storage() -> Option<PathBuf> {
    env::var_os(PHONE).map(PathBuf::from)
}

fn plug_in(storage: &Path) -> MtpDeviceInfo {
    register_virtual_device(&VirtualDeviceConfig {
        manufacturer: "Google".to_owned(),
        model: "Pixel_8".to_owned(),
        serial: "emulated".to_owned(),
        storages: vec![VirtualStorageConfig {
            description: "Internal storage".to_owned(),
            capacity: CAPACITY,
            backing_dir: storage.to_owned(),
            read_only: true,
        }],
        dates_include_offset: true,
        ..VirtualDeviceConfig::default()
    })
}

pub(crate) fn is_silent() -> bool {
    storage().is_some_and(|storage| storage.with_extension(SILENT).exists())
}

pub(crate) async fn until_unplugged() {
    while storage().is_some_and(|storage| storage.exists()) {
        Delay::new(NOTICED_WITHIN).await;
    }
}

pub(crate) fn plug_in_again() -> Option<u64> {
    let storage = storage()?.canonicalize().ok()?;
    Some(plug_in(&storage).location_id)
}

pub(crate) fn watch(on_change: &mut dyn FnMut(Option<MtpDeviceInfo>)) -> Result<Infallible> {
    let Some(storage) = storage() else {
        loop {
            thread::park();
        }
    };
    let mut phone = None;
    loop {
        match (phone.take(), storage.canonicalize()) {
            (None, Ok(storage)) => {
                let plugged_in = plug_in(&storage);
                on_change(Some(plugged_in.clone()));
                phone = Some(plugged_in);
            }
            (Some(gone), Err(_unplugged)) => {
                unregister_virtual_device(gone.location_id);
                thread::sleep(MISSED_AFTER);
                on_change(None);
            }
            (before, _) => phone = before,
        }
        thread::sleep(POLL);
    }
}
