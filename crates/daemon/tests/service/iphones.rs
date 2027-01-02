#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the owner of a phone"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use blikk_core::import::{Device, Folder, ShotKind, ShotState, Stage};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Copy, Request, Response};
use blikk_import::emulator::iphone::{Iphone, NAME, Trust};

use crate::bench::{Bench, View, photo, wait_until};

struct Desk {
    view: View,
    phone: Iphone,
    bench: Bench,
    open: Request,
}

impl Desk {
    fn with(prepare: impl FnOnce(&Path)) -> Self {
        let bench = Bench::start();
        let mut view = bench.view();
        let library = bench.add_library(&view);
        prepare(&bench.phone().join("DCIM/100APPLE"));
        let phone = bench.iphone();
        view.wait_until("seeing the iPhone", |view| !view.sources.is_empty());
        assert_eq!(view.sources[0].name, NAME);
        let device = view.sources[0].device.clone();
        assert!(matches!(device, Device::Iphone { .. }));
        let open = Request::OpenImport { device, library };
        Self {
            view,
            phone,
            bench,
            open,
        }
    }

    fn open(&mut self) {
        self.view.ask(self.open.clone()).unwrap();
    }

    fn wait_for(&mut self, stage: &Stage) {
        self.view.wait_until("the next stage", |view| {
            let import = view.import.as_ref();
            import.is_some_and(|import| import.stage == *stage)
        });
    }

    fn copy_all(&self) {
        self.view
            .ask(Request::Copy(Copy {
                shots: self.view.shots.iter().map(|shot| shot.id).collect(),
                folder: Some(Folder::try_from(PathBuf::from("Trip")).unwrap()),
                album: None,
            }))
            .unwrap();
    }

    fn wait_until_copied(&mut self, count: u64) {
        self.view.wait_until("copying", |view| {
            let import = view.import.as_ref().unwrap();
            import.copied == count && import.copying.is_none()
        });
    }

    fn states(&self) -> Vec<&ShotState> {
        self.view.shots.iter().map(|shot| &shot.state).collect()
    }
}

#[test]
fn photos_and_live_photos_are_copied_once_the_iphone_is_trusted() {
    let mut desk = Desk::with(|roll| {
        photo(&roll.join("IMG_0001.JPG"), 10);
        fs::write(roll.join("IMG_0001.MOV"), "the second around it").unwrap();
        photo(&roll.join("IMG_0002.JPG"), 90);
    });
    desk.open();
    desk.wait_for(&Stage::Locked);
    desk.phone.answer(Trust::Given);
    desk.wait_for(&Stage::Ready);
    let live = desk.view.shots.iter();
    let live = live.filter(|shot| shot.kind == ShotKind::Live).count();
    assert_eq!((desk.view.shots.len(), live), (2, 1));
    let preview = Request::Preview(desk.view.shots[0].id);
    let Response::Previewed(preview) = desk.view.ask(preview).unwrap() else {
        panic!("there is no preview");
    };
    assert!(image::open(preview).is_ok());
    let clips: Vec<_> = desk
        .view
        .shots
        .iter()
        .filter_map(|shot| desk.view.open_shot(shot.id).unwrap().0.motion)
        .collect();
    assert_eq!(clips.len(), 1);
    assert_eq!(fs::read(&clips[0]).unwrap(), b"the second around it");

    desk.copy_all();
    desk.wait_until_copied(2);
    let in_library: BTreeSet<_> = desk.bench.contents().into_values().collect();
    let on_phone: BTreeSet<_> = fs::read_dir(desk.bench.phone().join("DCIM/100APPLE"))
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(on_phone.len(), 3);
    assert_eq!(in_library, on_phone);
    assert!(!desk.phone.has_been_changed());
}

#[test]
fn an_iphone_that_is_back_at_once_starts_a_new_import() {
    let mut desk = Desk::with(|roll| {
        photo(&roll.join("IMG_0001.JPG"), 10);
    });
    desk.phone.answer(Trust::Given);
    desk.open();
    desk.wait_for(&Stage::Ready);
    desk.copy_all();
    desk.wait_until_copied(1);

    desk.phone.unplug();
    desk.phone.plug_in();
    desk.wait_for(&Stage::Failed(Problem::Disconnected));
    desk.view
        .wait_until("seeing the iPhone again", |view| !view.sources.is_empty());
    desk.open();
    desk.wait_for(&Stage::Ready);
    assert_eq!(desk.states(), [&ShotState::Known]);
}

#[test]
fn an_iphone_that_is_unplugged_while_it_copies_continues_later() {
    let film = |number: u8| vec![number; 40_000_000];
    let mut desk = Desk::with(|roll| {
        fs::create_dir_all(roll).unwrap();
        for number in 0..4 {
            fs::write(roll.join(format!("IMG_000{number}.MOV")), film(number)).unwrap();
        }
    });
    desk.phone.answer(Trust::Given);
    desk.open();
    desk.wait_for(&Stage::Ready);
    desk.copy_all();
    desk.view.wait_until("copying the first film", |view| {
        view.import.as_ref().is_some_and(|import| import.copied > 0)
    });
    desk.phone.unplug();
    desk.wait_for(&Stage::Failed(Problem::Disconnected));
    let trip = desk.bench.pictures().join("Trip");
    let copied: Vec<_> = fs::read_dir(trip)
        .unwrap()
        .map(|film| film.unwrap().metadata().unwrap().len())
        .collect();
    assert!((1..4).contains(&copied.len()), "{copied:?}");
    assert!(copied.iter().all(|bytes| *bytes == 40_000_000));
    wait_until("removing the unfinished film", || {
        desk.bench.contents().len() == copied.len()
    });

    desk.view
        .wait_until("losing the iPhone", |view| view.sources.is_empty());
    desk.phone.plug_in();
    desk.view
        .wait_until("seeing the iPhone again", |view| !view.sources.is_empty());
    desk.open();
    desk.wait_for(&Stage::Ready);
    desk.view.ask(Request::ContinueCopying).unwrap();
    desk.view.wait_until("copying the rest", |view| {
        let import = view.import.as_ref().unwrap();
        import.copied > 0 && import.copying.is_none()
    });
    let films: BTreeSet<_> = desk.bench.contents().into_values().collect();
    assert_eq!(films, (0..4).map(film).collect());
    assert_eq!(desk.bench.contents().len(), 4);
}

#[test]
fn an_iphone_that_does_not_trust_ends_the_import_until_it_is_asked_again() {
    let mut desk = Desk::with(|roll| {
        photo(&roll.join("IMG_0001.JPG"), 10);
    });
    desk.open();
    desk.wait_for(&Stage::Locked);
    desk.phone.answer(Trust::Denied);
    desk.wait_for(&Stage::Failed(Problem::Untrusted));
    desk.phone.answer(Trust::Asked);
    desk.open();
    desk.wait_for(&Stage::Locked);
    desk.view.ask(Request::LeaveImport).unwrap();
    desk.view
        .wait_until("leaving the import", |view| view.import.is_none());
}
