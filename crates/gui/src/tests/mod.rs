mod bench;
mod folders;
mod importing;
mod viewer;

use blikk_core::item::{AlbumId, Drive, Item, ItemId, Presence, Progress, Thumbnail};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Event, Request, Response, Snapshot};
use blikk_core::timeline::Change;
use rune::{Key, Mods, PathAction, PhysicalInput};

use crate::days::month_label;
use crate::layout::Spot;
use crate::state::Route;
use crate::{MIN_SIZE, SIZE};
use bench::{Bench, Screen, USUAL, album, library, photo, photos, snapshot};

const SIZES: [(f32, f32); 3] = [MIN_SIZE, SIZE, (2560.0, 1440.0)];

fn usual(count: i64, per_day: i64) -> Bench {
    Bench::new(USUAL, snapshot(photos(count, per_day)))
}

fn all_problems(mut visit: impl FnMut(Screen, &mut dyn FnMut(&Bench, &str))) -> Vec<String> {
    let mut problems = Vec::new();
    for size in SIZES {
        for (dark, language) in [(false, "en"), (true, "en"), (true, "de")] {
            let screen = Screen {
                size,
                dark,
                language,
            };
            visit(screen, &mut |bench, what| {
                let found = bench.problems(size.0).into_iter();
                problems.extend(found.map(|problem| format!("{what} on {screen:?}: {problem}")));
            });
        }
    }
    problems
}

fn first_in_view(bench: &Bench) -> &Item {
    let state = &bench.rt.state;
    let Some(Spot::Item(first)) = state.first_in_view() else {
        panic!("no photo is in view");
    };
    &state.shown[first]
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
        ..Snapshot::default()
    }
}

#[test]
fn every_screen_is_accessible_and_fits_the_window() {
    let problems = all_problems(|screen, check| {
        let mut bench = Bench::new(screen, with_drive(Presence::Offline));
        check(&bench, "photos");
        bench.click("check-1");
        check(&bench, "selection");
        bench.click("add-to-album");
        check(&bench, "album choice");
        bench.click("choose-new");
        check(&bench, "new album");
        bench.press(Key::Escape);
        bench.click("go-albums");
        check(&bench, "albums");
        bench.click("album-1");
        check(&bench, "album");
        bench.waiting_requests();
        folders::show_folders(&mut bench);
        check(&bench, "folders");
        bench.click("folder-0");
        let deep = "2024 - a very long name for a folder with many photos from a trip";
        let inside = folders::contents(&[(deep, 2), ("b", 3)], &[1]);
        folders::browse(&mut bench, "2024", inside);
        bench.click("folder-0");
        let inside = folders::contents(&[("b", 3)], &[1]);
        folders::browse(&mut bench, &format!("2024/{deep}"), inside);
        check(&bench, "inside a folder");
        bench.click("go-connect");
        check(&bench, "connecting a device");
        bench.click("go-settings");
        check(&bench, "settings");
        bench.click("go-photos");
        bench.click("toggle-sidebar");
        check(&bench, "without labels");
        bench.press(Key::Escape);
        bench.click("photo-2");
        bench.answer_open();
        check(&bench, "viewer");
        bench.click("viewer-info");
        check(&bench, "information");

        let empty = Snapshot {
            new_drives: vec![drive("SANDISK")],
            ..Snapshot::default()
        };
        check(&Bench::new(screen, empty), "welcome");
    });
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn the_language_is_changed_in_the_settings() {
    let mut bench = usual(3, 3);
    bench.click("go-settings");
    bench
        .rt
        .update(|state, tx| state.toast("Something in English", tx));
    bench.click("language-2");

    assert!(!bench.shows("Something in English"));
    assert!(bench.shows("Einstellungen") && bench.shows("Bibliotheken"));
    bench.click("go-photos");
    assert!(bench.shows("3 Elemente") && !bench.shows("items"));
    bench.click("go-settings");
    bench.click("language-1");
    assert!(bench.shows("Settings"));
}

#[test]
fn the_log_files_are_shown_from_the_settings() {
    let mut bench = usual(3, 3);
    bench.click("go-settings");
    bench.reveal("show-logs");
    bench.click("show-logs");

    let asked = bench.rt.take_path_requests();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].path.ends_with("state/service.log"));
    assert_eq!(asked[0].action, PathAction::Reveal);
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
fn a_photo_that_cannot_be_opened_says_why() {
    let mut bench = usual(1, 1);

    bench.click("photo-1");
    bench.request();
    bench.answer(Err(Problem::PhotoOffline));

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
fn a_late_album_does_not_leave_the_page() {
    let mut bench = usual(9, 3);
    bench.click("check-5");
    bench.click("add-to-album");
    bench.click("choose-new");
    bench.write("Lake");
    bench.press(Key::Enter);
    assert!(matches!(bench.request(), Request::CreateAlbum { .. }));
    bench.click("go-settings");
    bench.answer(Ok(Response::AlbumCreated(AlbumId(4))));

    assert_eq!(bench.rt.state.route, Route::Settings);
    assert!(bench.shows("Lake"));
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
    let mut bench = Bench::new(USUAL, with_drive(Presence::Online));
    assert!(bench.has("photo-8"));
    bench.click("photo-8");

    let libraries = with_drive(Presence::Offline).libraries;
    bench.tell(Event::Libraries(libraries));

    assert!(!bench.has("viewer"));
    assert!(!bench.has("photo-8"));
    assert!(bench.has("photo-2"));
    assert!(bench.shows("Plug in “Library 2” to see 3 more items"));

    bench.click("go-albums");
    bench.click("album-1");
    assert!(bench.shows("Plug in “Library 2” to see 1 more item"));
}

#[test]
fn an_album_on_an_unplugged_drive_is_not_called_empty() {
    let mut offline = with_drive(Presence::Offline);
    offline.albums = vec![album(1, &[8])];
    let mut bench = Bench::new(USUAL, offline);
    bench.click("go-albums");
    bench.click("album-1");

    assert!(bench.shows("These photos are on a drive"));
    assert!(!bench.shows("This album is empty"));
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
    let first = first_in_view(&bench).id;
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
fn the_scrubber_names_the_month_the_keyboard_goes_to() {
    let mut bench = usual(4000, 2);
    let first = bench.rt.state.scroll.label.get();
    assert!(!first.is_empty());
    bench.rt.update(|_, tx| tx.focus("scrubber", false));
    bench.settle();
    for _ in 0..20 {
        bench.press(Key::Right);
    }

    let scroll = &bench.rt.state.scroll;
    let month = bench.rt.state.layout.month_at(scroll.offset()).unwrap();
    assert_eq!(*scroll.label.get(), month_label(month.first_day));
    assert_ne!(scroll.label.get(), first);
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
        USUAL,
        Snapshot {
            libraries: vec![library(1, Presence::Online), library(2, Presence::Online)],
            ..snapshot(items)
        },
    );
    bench.rt.update(|state, tx| state.scroll.jump(9000.0, tx));
    bench.settle();
    let before = first_in_view(&bench).taken.0;

    bench.tell(Event::Libraries(vec![
        library(1, Presence::Online),
        library(2, Presence::Offline),
    ]));
    let after = first_in_view(&bench).taken.0;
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
    let bench = Bench::new(USUAL, importing);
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
fn arrow_keys_go_on_from_a_checkbox_and_a_day() {
    let mut bench = usual(40, 20);
    for (clicked, photo) in [("check-3", "photo-4"), ("select-day-1", "photo-1")] {
        bench.click(clicked);
        bench.rt.update(move |_, tx| tx.focus(clicked, false));
        bench.settle();
        bench.press(Key::Right);
        assert!(bench.element(photo).is_some_and(|photo| photo.focused));
    }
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
    let bench = Bench::new(USUAL, importing);

    assert!(bench.shows("120 of 480"));
    assert!(bench.has("photo-1"));
}

#[test]
fn a_huge_library_only_builds_what_is_visible() {
    let bench = usual(100_000, 9);

    assert!(bench.rt.elements().len() < 1500);
}
