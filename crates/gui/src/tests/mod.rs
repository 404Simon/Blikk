mod bench;

use blikk_core::item::{AlbumId, Drive, ItemId, Kind, Presence, Progress, Thumbnail};
use blikk_core::protocol::{Event, Opened, Request, Response, Snapshot};
use blikk_core::timeline::Change;
use rune::{Key, Mods, PhysicalInput};

use crate::state::Route;
use crate::{MIN_SIZE, SIZE};
use bench::{Bench, album, library, photo, photos, snapshot};

const SIZES: [(f32, f32); 3] = [MIN_SIZE, SIZE, (2560.0, 1440.0)];

fn usual(count: i64, per_day: i64) -> Bench {
    Bench::new(SIZE, true, snapshot(photos(count, per_day)))
}

fn drive(name: &str) -> Drive {
    Drive {
        volume: format!("volume of {name}"),
        name: name.to_owned(),
    }
}

fn with_drive(presence: Presence) -> Snapshot {
    let mut items = photos(6, 3);
    items.extend((7..=9).map(|id| photo(id, 2, 0)));
    Snapshot {
        libraries: vec![library(1, Presence::Online), library(2, presence)],
        albums: vec![album(1, &[2, 8])],
        new_drives: vec![drive("SANDISK")],
        items,
    }
}

#[test]
fn every_screen_is_accessible_and_fits_the_window() {
    let mut problems = Vec::new();
    for size in SIZES {
        for dark in [false, true] {
            let mut bench = Bench::new(size, dark, with_drive(Presence::Offline));
            let mut check = |bench: &mut Bench, what: &str| {
                let found = bench.problems(size.0);
                problems.extend(
                    found
                        .into_iter()
                        .map(|problem| format!("{what} at {size:?}, dark {dark}: {problem}")),
                );
            };
            check(&mut bench, "photos");
            bench.click("check-1");
            check(&mut bench, "selection");
            bench.click("add-to-album");
            check(&mut bench, "album choice");
            bench.click("choose-new");
            check(&mut bench, "new album");
            bench.press(Key::Escape);
            bench.click("go-albums");
            check(&mut bench, "albums");
            bench.click("album-1");
            check(&mut bench, "album");
            bench.click("go-settings");
            check(&mut bench, "settings");
            bench.click("go-photos");
            bench.click("toggle-sidebar");
            check(&mut bench, "without labels");
            bench.press(Key::Escape);
            bench.click("photo-2");
            bench.answer_open();
            check(&mut bench, "viewer");
            bench.click("viewer-info");
            check(&mut bench, "information");

            let empty = Snapshot {
                libraries: Vec::new(),
                albums: Vec::new(),
                new_drives: vec![drive("SANDISK")],
                items: Vec::new(),
            };
            check(&mut Bench::new(size, dark, empty), "welcome");
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn the_viewer_goes_through_the_photos_and_back() {
    let mut bench = usual(9, 3);

    bench.click("photo-4");
    let asked = [(); 3].map(|()| bench.answer_open());
    assert_eq!(asked, [4, 5, 3].map(ItemId));

    bench.press(Key::Right);
    bench.press(Key::Right);
    assert!(bench.has("viewed-6"));
    bench.press(Key::Left);
    assert!(bench.has("viewed-5"));

    bench.press(Key::Escape);
    assert!(!bench.has("viewer"));
    assert!(bench.element("photo-5").is_some_and(|photo| photo.focused));
}

#[test]
fn a_video_plays_on_its_own_and_pauses() {
    let mut items = photos(3, 3);
    items[0].kind = Kind::Video { milliseconds: 3000 };
    let mut bench = Bench::new(SIZE, true, snapshot(items));
    let file = bench.video();

    bench.click("photo-1");
    bench.request();
    bench.answer(Ok(Response::Opened(Opened {
        display: file.clone(),
        file,
        motion: None,
        bytes: 1000,
    })));
    assert!(bench.shows("0:00 / 0:03"));
    bench.wait_seconds(1.5);
    assert!(bench.shows("0:01 / 0:03"));

    bench.click("play");
    bench.wait_seconds(1.5);
    assert!(bench.shows("0:01 / 0:03"));
}

#[test]
fn a_photo_that_cannot_be_opened_says_why() {
    let mut bench = usual(1, 1);

    bench.click("photo-1");
    bench.request();
    bench.answer(Err("connect the drive to open this photo".to_owned()));

    assert!(bench.shows("Connect the drive to open this photo"));
}

#[test]
fn selected_photos_become_an_album_in_the_order_they_are_shown() {
    let mut bench = usual(9, 3);

    bench.click("check-7");
    bench
        .rt
        .physical_input(PhysicalInput::Modifiers(Mods::SHIFT));
    bench.click("photo-5");
    bench
        .rt
        .physical_input(PhysicalInput::Modifiers(Mods::default()));
    assert!(bench.shows("3 selected"));
    bench.click("add-to-album");
    bench.click("choose-new");
    bench.write("Lake");
    bench.press(Key::Enter);

    let items = [5, 6, 7].map(ItemId).to_vec();
    let name = "Lake".to_owned();
    assert_eq!(bench.request(), Request::CreateAlbum { name, items });
    bench.tell(Event::Albums(vec![album(4, &[5, 6, 7])]));
    bench.answer(Ok(Response::AlbumCreated(AlbumId(4))));
    assert_eq!(bench.rt.state.route, Route::Album(AlbumId(4)));
    assert!(bench.has("photo-6"));
    assert!(!bench.has("photo-1"));
}

#[test]
fn a_day_is_selected_at_once() {
    let mut bench = usual(9, 3);

    bench.click("select-day-4");
    assert!(bench.shows("3 selected"));
    bench.click("select-day-4");
    assert!(!bench.has("selection-bar"));
}

#[test]
fn an_unplugged_drive_hides_its_photos_and_asks_for_it() {
    let mut bench = Bench::new(SIZE, true, with_drive(Presence::Online));
    assert!(bench.has("photo-8"));
    bench.click("photo-8");

    let libraries = with_drive(Presence::Offline).libraries;
    bench.tell(Event::Libraries(libraries));

    assert!(!bench.has("viewer"));
    assert!(!bench.has("photo-8"));
    assert!(bench.has("photo-2"));
    assert!(bench.shows("Plug in “Library 2” to see 3 items more"));

    bench.click("go-albums");
    bench.click("album-1");
    assert!(bench.shows("Plug in “Library 2” to see 1 item more"));
}

#[test]
fn a_new_drive_is_offered_until_it_is_put_off() {
    let mut bench = usual(3, 3);
    let drives = vec![drive("SANDISK"), drive("CANON")];
    bench.tell(Event::NewDrives(drives.clone()));
    assert!(bench.shows("“SANDISK” is connected"));

    bench.click("drive-later");
    assert!(bench.shows("“CANON” is connected"));
    bench.click("drive-ignore");
    let volume = drives[1].volume.clone();
    assert_eq!(bench.request(), Request::IgnoreDrive { volume });
    bench.tell(Event::NewDrives(drives[..1].to_vec()));
    assert!(!bench.has("drive"));

    bench.tell(Event::NewDrives(Vec::new()));
    bench.tell(Event::NewDrives(drives[..1].to_vec()));
    assert!(bench.shows("“SANDISK” is connected"));
}

#[test]
fn photos_keep_their_place_when_others_arrive_or_the_window_changes() {
    let mut bench = usual(3000, 7);
    bench.rt.update(|state, tx| state.scroll.jump(9000.0, tx));
    bench.settle();
    let first = bench.rt.state.first_in_view().unwrap().id;
    let key = format!("photo-{}", first.0);
    let top = bench.element(&key).unwrap().rect[1];

    bench.tell(Event::Items(Change {
        upserted: (5000..5040).map(|id| photo(id, 1, -1)).collect(),
        removed: Vec::new(),
    }));
    assert!((bench.element(&key).unwrap().rect[1] - top).abs() < 1.0);

    bench.click("toggle-sidebar");
    let [_, moved, _, height] = bench.element(&key).unwrap().rect;
    assert!(moved + height > 0.0 && moved < SIZE.1 / 2.0, "{moved}");
}

#[test]
fn the_scrubber_jumps_through_the_years() {
    let mut bench = usual(4000, 2);

    let [x, y, width, height] = bench.element("scrubber").unwrap().rect;
    bench.rt.pointer_move(x + width / 2.0, y + 30.0);
    bench.rt.pointer_down(x + width / 2.0, y + 30.0);
    bench.rt.pointer_move(x + width / 2.0, y + height);
    bench.rt.pointer_up(x + width / 2.0, y + height);
    bench.settle();

    assert!(bench.has("photo-4000"));
    assert!(!bench.has("photo-1"));
}

#[test]
fn the_end_of_the_timeline_is_left_with_one_step() {
    let mut bench = usual(400, 2);
    bench.rt.update(|state, tx| state.scroll.jump(1.0e6, tx));
    bench.settle();
    let end = bench.rt.state.scroll.offset();
    bench.rt.update(|_, tx| tx.focus("scrubber", false));
    bench.settle();
    for _ in 0..5 {
        bench.press(Key::Right);
    }
    bench.press(Key::Left);

    assert!(bench.rt.state.scroll.offset() < end);
}

#[test]
fn the_marker_keeps_up_when_photos_arrive() {
    let mut bench = usual(3000, 7);
    bench.rt.update(|state, tx| state.scroll.jump(9000.0, tx));
    bench.settle();
    let before = bench.rt.state.scroll.marker.get()[1];

    bench.tell(Event::Items(Change {
        upserted: (5000..9000).map(|id| photo(id, 1, 500)).collect(),
        removed: Vec::new(),
    }));
    assert!(bench.rt.state.scroll.marker.get()[1] < before / 1.2);
}

#[test]
fn an_unplugged_drive_leaves_the_others_where_they_are() {
    let mut items = photos(2000, 7);
    items.extend((3000..4000).map(|id| photo(id, 2, (id - 3000) / 5)));
    let mut bench = Bench::new(
        SIZE,
        true,
        Snapshot {
            libraries: vec![library(1, Presence::Online), library(2, Presence::Online)],
            ..snapshot(items)
        },
    );
    bench.rt.update(|state, tx| state.scroll.jump(9000.0, tx));
    bench.settle();
    let before = bench.rt.state.first_in_view().unwrap().taken.0;

    bench.tell(Event::Libraries(vec![
        library(1, Presence::Online),
        library(2, Presence::Offline),
    ]));
    let after = bench.rt.state.first_in_view().unwrap().taken.0;
    assert!(
        (after - before).abs() <= 2 * 86_400,
        "{}",
        (after - before) / 86_400
    );
}

#[test]
fn a_deleted_album_leads_back_to_the_others() {
    let mut bench = usual(9, 3);
    bench.click("go-albums");
    bench.click("album-1");
    bench.tell(Event::Albums(vec![album(2, &[])]));

    assert_eq!(bench.rt.state.route, Route::Albums);
}

#[test]
fn the_first_folder_after_the_last_one_shows_its_photos() {
    let mut bench = usual(9, 3);
    bench.click("go-settings");
    bench.tell(Event::Libraries(Vec::new()));
    bench.tell(Event::Libraries(vec![library(3, Presence::Online)]));

    assert_eq!(bench.rt.state.route, Route::Photos);
}

#[test]
fn a_library_is_highlighted_with_its_progress() {
    let mut importing = snapshot(photos(3, 3));
    importing.libraries[0].progress = Some(Progress {
        done: 120,
        total: 480,
    });
    let bench = Bench::new(SIZE, true, importing);
    let entry = bench.element("go-library-1").unwrap().rect;
    let mut elements = bench.rt.elements().into_iter();
    let progress = elements
        .find(|element| element.text.as_deref() == Some("120 of 480"))
        .unwrap()
        .rect;

    assert!(progress[1] + progress[3] <= entry[1] + entry[3]);
}

#[test]
fn arrow_keys_reach_photos_out_of_view() {
    let mut bench = usual(3000, 7);
    for _ in 0..60 {
        bench.press(Key::Down);
    }
    let elements = bench.rt.elements();
    let focused = elements.iter().find(|element| element.focused).unwrap();
    assert!(focused.rect[1] >= 0.0 && focused.rect[1] + focused.rect[3] <= SIZE.1);
    assert!(bench.rt.state.scroll.offset() > 1000.0);
}

#[test]
fn arrow_keys_walk_through_the_grid() {
    let mut bench = usual(40, 40);
    bench.press(Key::Down);
    bench.press(Key::Right);
    assert!(bench.element("photo-2").is_some_and(|photo| photo.focused));
    bench.press(Key::Down);
    bench.press(Key::Up);
    assert!(bench.element("photo-2").is_some_and(|photo| photo.focused));
    bench.press(Key::Enter);
    assert!(bench.has("viewed-2"));
}

#[test]
fn an_import_shows_how_far_it_is() {
    let mut importing = snapshot(photos(3, 3));
    for item in &mut importing.items {
        item.thumbnail = Thumbnail::Pending;
    }
    importing.libraries[0].progress = Some(Progress {
        done: 120,
        total: 480,
    });
    let bench = Bench::new(SIZE, true, importing);

    assert!(bench.shows("120 of 480"));
    assert!(bench.has("photo-1"));
}

#[test]
fn a_huge_library_only_builds_what_is_visible() {
    let bench = usual(100_000, 9);

    assert!(bench.rt.elements().len() < 1500);
}
