#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the owner of a phone"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use blikk_core::import::{Device, Folder, ShotKind, ShotState, Stage};
use blikk_core::protocol::{Copy, Request, Response};
use blikk_import::emulator::iphone::{NAME, Trust};

use crate::bench::{Bench, View, photo};

fn stage(view: &View) -> Option<&Stage> {
    view.import.as_ref().map(|import| &import.stage)
}

#[test]
fn photos_and_live_photos_are_copied_once_the_iphone_is_trusted() {
    let bench = Bench::start();
    let mut view = bench.view();
    let library = bench.add_library(&view);
    let roll = bench.phone().join("DCIM/100APPLE");
    photo(&roll.join("IMG_0001.JPG"), 10);
    fs::write(roll.join("IMG_0001.MOV"), "the second around it").unwrap();
    photo(&roll.join("IMG_0002.JPG"), 90);
    let phone = bench.iphone();

    view.wait_until("seeing the iPhone", |view| !view.sources.is_empty());
    assert_eq!(view.sources[0].name, NAME);
    let device = view.sources[0].device.clone();
    assert!(matches!(device, Device::Iphone { .. }));
    let open = Request::OpenImport { device, library };
    view.ask(open.clone()).unwrap();
    view.wait_until("waiting for trust", |view| {
        stage(view) == Some(&Stage::Locked)
    });
    phone.answer(Trust::Given);
    view.wait_until("listing the iPhone", |view| {
        stage(view) == Some(&Stage::Ready) && !view.shots.is_empty()
    });
    let kinds: BTreeSet<_> = view
        .shots
        .iter()
        .map(|shot| shot.kind == ShotKind::Live)
        .collect();
    assert_eq!((view.shots.len(), kinds.len()), (2, 2));
    let Response::Previewed(preview) = view.ask(Request::Preview(view.shots[0].id)).unwrap() else {
        panic!("there is no preview");
    };
    assert!(image::open(preview).is_ok());

    view.ask(Request::Copy(Copy {
        shots: view.shots.iter().map(|shot| shot.id).collect(),
        folder: Some(Folder::try_from(PathBuf::from("Trip")).unwrap()),
        album: None,
    }))
    .unwrap();
    view.wait_until("copying", |view| {
        let import = view.import.as_ref().unwrap();
        import.copied == 2 && import.copying.is_none()
    });
    let in_library: BTreeSet<_> = bench.contents().into_values().collect();
    let on_phone: BTreeSet<_> = fs::read_dir(&roll)
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(on_phone.len(), 3);
    assert_eq!(in_library, on_phone);
    assert!(!phone.has_been_changed());

    phone.unplug();
    view.wait_until("ending the import", |view| view.sources.is_empty());
    phone.plug_in();
    view.wait_until("seeing the iPhone again", |view| !view.sources.is_empty());
    view.ask(open).unwrap();
    view.wait_until("listing the iPhone again", |view| {
        stage(view) == Some(&Stage::Ready) && !view.shots.is_empty()
    });
    assert!(view.shots.iter().all(|shot| shot.state == ShotState::Known));
}
