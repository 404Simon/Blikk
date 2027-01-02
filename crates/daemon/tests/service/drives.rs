use std::path::Path;
use std::time::Duration;

use blikk_core::item::{Drive, Place};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Request, Response};
use blikk_library::store::Store;

use crate::bench::Bench;
use crate::computer::Computer;

const MOUNTED_WITHIN: Duration = Duration::from_secs(10);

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
    computer.plug("other", "SANDISK", false, &bench.pictures());
    computer.plug("known", "TRIPS", false, &bench.pictures());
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

    computer.plug("internal", "WINDOWS", true, &bench.pictures());
    computer.plug("stick", "SANDISK", false, &bench.pictures());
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
    assert_eq!(gone, Err(Problem::Disconnected));

    view.ask(Request::IgnoreDrive { volume }).unwrap();
    bench.kill_and_restart();
    let mut view = bench.view();
    computer.plug("stick", "SANDISK", false, &bench.pictures());
    computer.plug("card", "CANON", false, &bench.pictures());
    view.wait_until("noticing only the other drive", |view| {
        names(&view.new_drives) == ["CANON"]
    });
}
