#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the owner of a phone"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use blikk_core::import::{Device, Folder, ShotId, ShotKind, ShotState, Stage};
use blikk_core::item::{LibraryId, Size};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Copy, Request, Response};
use blikk_core::scanned::Scanned;
use gstreamer::prelude::*;

use crate::bench::{Bench, View, photo, wait_until};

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

fn film(path: &Path) {
    gstreamer::init().unwrap();
    let pipeline = gstreamer::parse::launch(&format!(
        "videotestsrc num-buffers=60 pattern=snow ! video/x-raw,width=1920,height=1080,framerate=30/1
         ! jpegenc ! qtmux ! filesink location=\"{}\"",
        path.display()
    ))
    .unwrap();
    pipeline.set_state(gstreamer::State::Playing).unwrap();
    let ended = pipeline.bus().unwrap().timed_pop_filtered(
        gstreamer::ClockTime::from_seconds(20),
        &[gstreamer::MessageType::Eos, gstreamer::MessageType::Error],
    );
    pipeline.set_state(gstreamer::State::Null).unwrap();
    assert_eq!(ended.unwrap().type_(), gstreamer::MessageType::Eos);
}

#[test]
fn the_preview_of_a_large_video_is_drawn_from_a_part_of_it() {
    let mut desk = Desk::with_phone(1);
    let path = desk.bench.phone().join("DCIM/Camera/film.mp4");
    film(&path);
    assert!(fs::metadata(path).unwrap().len() > 20_000_000);
    desk.open();
    let mut shots = desk.view.shots.iter();
    let film = shots.find(|shot| shot.kind == ShotKind::Video);

    let preview = Request::Preview(film.unwrap().id);
    let Response::Previewed(preview) = desk.view.ask(preview).unwrap() else {
        panic!("there is no preview");
    };
    assert!(image::open(preview).is_ok());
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
fn photos_and_videos_are_opened_before_they_are_imported() {
    let mut desk = Desk::with_phone(1);
    let camera = desk.bench.phone().join("DCIM/Camera");
    let film: Vec<u8> = (0..=u8::MAX).cycle().take(20_000_000).collect();
    fs::write(camera.join("film.mp4"), &film).unwrap();
    desk.open();
    let of_kind = |kind| {
        let mut shots = desk.view.shots.iter();
        shots.find(|shot| shot.kind == kind).unwrap().id
    };

    let (photo, size) = desk.view.open_shot(of_kind(ShotKind::Photo)).unwrap();
    assert_eq!(
        size,
        Some(Size {
            width: 64,
            height: 48
        })
    );
    assert_eq!(photo.display, photo.file);
    assert_eq!(
        fs::read(&photo.file).unwrap(),
        fs::read(camera.join("0.jpg")).unwrap()
    );
    let (video, _) = desk.view.open_shot(of_kind(ShotKind::Video)).unwrap();
    assert_eq!(video.bytes, 20_000_000);
    assert!(fs::read(&video.file).unwrap() == film);
    assert!(video.file.starts_with(&desk.bench.paths.cache));
    assert!(desk.bench.contents().is_empty());

    desk.view.ask(Request::LeaveImport).unwrap();
    wait_until("removing what was opened", || !video.file.exists());
}

#[test]
fn only_what_was_opened_last_is_kept() {
    let mut desk = Desk::with_phone(20);
    desk.open();
    let opened: Vec<_> = desk
        .missing()
        .into_iter()
        .map(|shot| desk.view.open_shot(shot).unwrap().0.file)
        .collect();

    let kept = opened.iter().filter(|file| file.exists()).count();
    assert_eq!(kept, 6);
    assert!(opened[19].exists());
    let again = desk.view.open_shot(desk.missing()[0]).unwrap().0.file;
    assert!(again.exists());

    desk.bench.kill_and_restart();
    wait_until("tidying up", || !again.exists());
}

#[test]
fn a_video_is_opened_while_others_are_copied() {
    let mut desk = Desk::with_phone(1);
    for name in ["a.mp4", "b.mp4"] {
        let film = desk.bench.phone().join("DCIM/Camera").join(name);
        fs::File::create(film).unwrap().set_len(60_000_000).unwrap();
    }
    desk.open();
    let videos: Vec<_> = desk
        .view
        .shots
        .iter()
        .filter(|shot| shot.kind == ShotKind::Video)
        .map(|shot| shot.id)
        .collect();
    desk.view
        .ask(Request::Copy(Copy {
            shots: vec![videos[0]],
            folder: None,
            album: None,
        }))
        .unwrap();

    let (video, _) = desk.view.open_shot(videos[1]).unwrap();
    assert_eq!(fs::metadata(video.file).unwrap().len(), 60_000_000);
    desk.view.wait_until("the end of the copy", |view| {
        let import = view.import.as_ref().unwrap();
        import.copied == 1 && import.copying.is_none()
    });
}

#[test]
fn a_large_copy_does_not_hold_up_previews() {
    let mut desk = Desk::with_phone(2);
    let film = desk.bench.phone().join("DCIM/Camera/film.mp4");
    fs::File::create(film)
        .unwrap()
        .set_len(400_000_000)
        .unwrap();
    desk.open();
    let of_kind = |kind| {
        let mut shots = desk.view.shots.iter();
        shots.find(|shot| shot.kind == kind).unwrap().id
    };
    let (film, photo) = (of_kind(ShotKind::Video), of_kind(ShotKind::Photo));
    desk.view
        .ask(Request::Copy(Copy {
            shots: vec![film],
            folder: None,
            album: None,
        }))
        .unwrap();

    desk.view.wait_until("copying the first bytes", |view| {
        let copying = view.import.as_ref().and_then(|import| import.copying);
        copying.is_some_and(|copying| copying.done_bytes > 0)
    });
    let preview = desk.view.ask(Request::Preview(photo));
    assert!(matches!(preview, Ok(Response::Previewed(_))), "{preview:?}");
    desk.view.wait_until("the end of the copy", |view| {
        view.import.as_ref().unwrap().copying.is_none()
    });
    let states = desk.view.shots.iter().map(|shot| &shot.state);
    assert_eq!(
        states.filter(|state| **state == ShotState::Copied).count(),
        1
    );
}

#[test]
fn an_unplugged_phone_ends_the_import_until_it_is_back() {
    let mut desk = Desk::with_phone(3);
    desk.open();
    let away = desk.bench.phone().with_extension("away");
    fs::rename(desk.bench.phone(), &away).unwrap();

    desk.view.wait_until("ending the import", |view| {
        stage(view) == Some(&Stage::Failed(Problem::Disconnected))
    });
    assert_eq!(desk.view.sources.len(), 0);
    assert_eq!(
        desk.view.ask(Request::Preview(ShotId(0))),
        Err(Problem::NoImport)
    );

    fs::rename(away, desk.bench.phone()).unwrap();
    desk.view
        .wait_until("seeing the phone again", |view| !view.sources.is_empty());
    desk.open();
    desk.copy(desk.missing(), "Trip");
    assert_eq!(desk.bench.contents().len(), 3);
}

#[test]
fn the_log_tells_what_happened_in_a_few_lines() {
    let mut desk = Desk::with_phone(20);
    desk.open();
    desk.copy(desk.missing()[..5].to_vec(), "Cat");
    fs::rename(
        desk.bench.phone(),
        desk.bench.phone().with_extension("away"),
    )
    .unwrap();
    desk.view.wait_until("ending the import", |view| {
        stage(view) == Some(&Stage::Failed(Problem::Disconnected))
    });
    desk.bench.kill();

    let log = fs::read_to_string(desk.bench.paths.service_log()).unwrap();
    let told = [
        "starts",
        "library 1 is Pictures",
        "connected devices: [Pixel 8]",
        "import from Pixel 8 into library 1",
        "Pixel 8 has 20 photos and videos",
        "20 shots are not imported yet",
        "copying 5 shots",
        "copied 5, failed 0",
        "connected devices: []",
    ];
    let mut rest = log.as_str();
    for event in told {
        let (_, after) = rest
            .split_once(event)
            .unwrap_or_else(|| panic!("{event} is missing or out of order in\n{log}"));
        rest = after;
    }
    assert!(log.contains("the import from Pixel 8 ended"), "{log}");
    assert!(!log.contains("emulated"), "{log}");
    assert!(log.lines().count() < 40, "{log}");
}

#[test]
fn the_chosen_folders_of_a_phone_are_kept_for_the_next_time() {
    let mut desk = Desk::with_phone(3);
    let phone = desk.bench.phone();
    photo(&phone.join("DCIM/Screenshots/a.jpg"), 100);
    photo(&phone.join("Pictures/Trip/b.jpg"), 120);
    photo(&phone.join("Pictures/Chat/c.jpg"), 140);
    desk.open();
    assert_eq!(desk.missing().len(), 3);
    let scanned = |desk: &Desk| desk.view.import.as_ref().unwrap().scanned.clone();
    let device = desk.view.sources[0].device.clone();
    assert_eq!(scanned(&desk), Scanned::usual(&device));

    let folders = |desk: &Desk, parent: &str| desk.view.ask(Request::Folders(parent.into()));
    let expected = |paths: [&str; 2]| Ok(Response::Folders(paths.map(PathBuf::from).to_vec()));
    assert_eq!(folders(&desk, ""), expected(["DCIM", "Pictures"]));
    let inside = ["Pictures/Chat", "Pictures/Trip"];
    assert_eq!(folders(&desk, "Pictures"), expected(inside));

    let mut chosen = scanned(&desk);
    chosen.set(Path::new("Pictures"), true);
    chosen.set(Path::new("Pictures/Chat"), false);
    desk.view.ask(Request::Scan(chosen.clone())).unwrap();
    desk.view.wait_until("listing the chosen folders", |view| {
        stage(view) == Some(&Stage::Ready) && view.shots.len() == 4
    });
    assert_eq!(scanned(&desk), chosen);
    desk.copy(desk.missing()[..1].to_vec(), "Trip");

    desk.bench.kill_and_restart();
    desk.view = desk.bench.view();
    desk.view
        .wait_until("seeing the phone again", |view| !view.sources.is_empty());
    desk.open();
    assert_eq!(scanned(&desk), chosen);
    assert_eq!(desk.view.shots.len(), 4);
    assert_eq!(desk.missing().len(), 3);
}

#[test]
fn a_phone_is_never_scanned_for_nothing() {
    let mut desk = Desk::with_phone(3);
    let nothing = Request::Scan(Scanned::default());
    assert_eq!(desk.view.ask(nothing.clone()), Err(Problem::NoImport));
    desk.open();
    assert_eq!(desk.view.ask(nothing), Err(Problem::NoImport));
    assert_eq!(desk.missing().len(), 3);
}
