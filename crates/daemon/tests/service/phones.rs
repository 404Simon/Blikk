#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the owner of a phone"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use blikk_core::import::{Device, Folder, ShotId, ShotState, Stage};
use blikk_core::item::LibraryId;
use blikk_core::protocol::{Copy, Request, Response};

use crate::bench::{Bench, View, photo};

struct Desk {
    bench: Bench,
    view: View,
    library: LibraryId,
}

impl Desk {
    fn with_phone(photos: u8) -> Self {
        let bench = Bench::prepare().with_phone().launch();
        let mut view = bench.view();
        let library = bench.add_library(&view);
        assert_eq!(view.sources.len(), 0);
        let arriving = bench.phone().with_extension("arriving");
        for shade in 0..photos {
            photo(
                &arriving.join(format!("DCIM/Camera/{shade}.jpg")),
                shade * 6,
            );
        }
        fs::rename(arriving, bench.phone()).unwrap();
        view.wait_until("seeing the phone", |view| !view.sources.is_empty());
        assert_eq!(view.sources[0].name, "Pixel 8");
        Self {
            bench,
            view,
            library,
        }
    }

    fn open(&mut self) {
        let device = self.view.sources[0].device.clone();
        assert!(matches!(device, Device::Android { .. }));
        let library = self.library;
        self.view
            .ask(Request::OpenImport { device, library })
            .unwrap();
        self.view.wait_until("listing the phone", |view| {
            stage(view) == Some(&Stage::Ready) && !view.shots.is_empty()
        });
    }

    fn missing(&self) -> Vec<ShotId> {
        let shots = self.view.shots.iter();
        shots
            .filter(|shot| shot.state == ShotState::New)
            .map(|shot| shot.id)
            .collect()
    }

    fn copy(&mut self, shots: Vec<ShotId>, folder: &str) {
        let before = self.view.import.as_ref().unwrap().copied;
        let copied = before + u64::try_from(shots.len()).unwrap();
        let folder = Folder::try_from(PathBuf::from(folder)).unwrap();
        self.view
            .ask(Request::Copy(Copy {
                shots,
                folder: Some(folder),
                album: None,
            }))
            .unwrap();
        self.view.wait_until("copying", |view| {
            let import = view.import.as_ref().unwrap();
            import.copied == copied && import.copying.is_none()
        });
    }
}

fn stage(view: &View) -> Option<&Stage> {
    view.import.as_ref().map(|import| &import.stage)
}

#[test]
fn photos_are_sorted_from_a_phone_in_several_rounds() {
    let mut desk = Desk::with_phone(20);
    desk.open();
    assert_eq!(desk.missing().len(), 20);

    let cats = desk.missing()[..5].to_vec();
    desk.copy(cats, "Cat");
    assert_eq!(desk.missing().len(), 15);
    let trip = desk.missing()[..10].to_vec();
    desk.copy(trip, "Trips/Norway");
    assert_eq!(desk.missing().len(), 5);

    desk.view.ask(Request::LeaveImport).unwrap();
    desk.view.wait_until("closing the import", |view| {
        stage(view) == Some(&Stage::Closed)
    });
    desk.open();
    assert_eq!(desk.missing().len(), 5);
    desk.copy(desk.missing(), "Rest");

    assert_eq!(desk.missing(), []);
    let on_phone: BTreeSet<_> = fs::read_dir(desk.bench.phone().join("DCIM/Camera"))
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    let in_library: BTreeSet<_> = desk.bench.contents().into_values().collect();
    assert_eq!(on_phone.len(), 20);
    assert_eq!(in_library, on_phone);
}

#[test]
fn previews_come_from_the_phone_even_while_it_copies() {
    let mut desk = Desk::with_phone(40);
    desk.open();
    let shots = desk.missing();
    desk.view
        .ask(Request::Copy(Copy {
            shots: shots.clone(),
            folder: None,
            album: None,
        }))
        .unwrap();

    for shot in &shots {
        let preview = desk.view.ask(Request::Preview(*shot)).unwrap();
        let Response::Previewed(preview) = preview else {
            panic!("{preview:?}");
        };
        assert!(image::open(preview).is_ok());
    }
    desk.view.wait_until("copying", |view| {
        let import = view.import.as_ref().unwrap();
        import.copied == 40 && import.copying.is_none()
    });
    let previews = fs::read_dir(desk.bench.paths.cache.join("import")).unwrap();
    assert_eq!(previews.count(), 40);
}

#[test]
fn an_unplugged_phone_ends_the_import_until_it_is_back() {
    let mut desk = Desk::with_phone(3);
    desk.open();
    let away = desk.bench.phone().with_extension("away");
    fs::rename(desk.bench.phone(), &away).unwrap();

    desk.view.wait_until("ending the import", |view| {
        stage(view) == Some(&Stage::Failed("Pixel 8 was disconnected".to_owned()))
    });
    assert_eq!(desk.view.sources.len(), 0);
    assert_eq!(
        desk.view.ask(Request::Preview(ShotId(0))),
        Err("there is no open import".to_owned())
    );

    fs::rename(away, desk.bench.phone()).unwrap();
    desk.view
        .wait_until("seeing the phone again", |view| !view.sources.is_empty());
    desk.open();
    desk.copy(desk.missing(), "Trip");
    assert_eq!(desk.bench.contents().len(), 3);
}
