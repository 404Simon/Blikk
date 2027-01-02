use std::path::{Path, PathBuf};

use blikk_core::item::{Contents, ItemId, LibraryId, Presence, Subfolder};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Event, Request, Response};
use blikk_core::timeline::Change;
use rune::Key;

use super::bench::{Bench, Screen, USUAL, library, photo, photos, snapshot};
use super::{usual, with_drive};
use crate::layout::Spot;
use crate::state::Route;
use crate::viewer::Target;
use crate::{MIN_SIZE, SIZE};

const LIBRARY: LibraryId = LibraryId(1);

pub(super) fn contents(folders: &[(&str, i64)], items: &[i64]) -> Contents {
    let folders = folders.iter().map(|(name, cover)| Subfolder {
        name: PathBuf::from(name),
        items: 2,
        cover: ItemId(*cover),
    });
    Contents {
        folders: folders.collect(),
        items: items.iter().copied().map(ItemId).collect(),
    }
}

pub(super) fn browse(bench: &mut Bench, expected: &str, contents: Contents) {
    let folder = PathBuf::from(expected);
    let library = LIBRARY;
    assert_eq!(bench.request(), Request::Browse { library, folder });
    bench.answer(Ok(Response::Browsed(contents)));
}

fn root() -> Contents {
    contents(&[("2024", 5), ("2025", 3)], &[1, 2])
}

pub(super) fn show_folders(bench: &mut Bench) {
    bench.click("go-library-1");
    bench.click("show-as-1");
    browse(bench, "", root());
}

fn browsing() -> Bench {
    let mut bench = usual(9, 3);
    show_folders(&mut bench);
    bench
}

fn folder(bench: &Bench) -> &Path {
    bench.rt.state.browsed_folder().unwrap()
}

fn is_focused(bench: &Bench, key: &str) -> bool {
    bench.element(key).is_some_and(|element| element.focused)
}

#[test]
fn a_library_shows_its_folders_and_what_is_beside_them() {
    let bench = browsing();

    assert!(bench.shows("2024") && bench.shows("2025"));
    assert!(bench.has("photo-1") && bench.has("photo-2"));
    assert!(!bench.has("photo-3"));
    assert!(bench.shows("2 items"));
}

#[test]
fn the_view_is_remembered_for_each_library() {
    let mut both = with_drive(Presence::Online);
    both.new_drives.clear();
    let mut bench = Bench::new(USUAL, both);
    show_folders(&mut bench);

    bench.click("go-library-2");
    assert!(bench.has("photo-8"));
    assert_eq!(bench.waiting_requests(), []);
    bench.click("go-photos");
    assert!(bench.has("photo-3") && !bench.has("show-as-1"));

    bench.click("go-library-1");
    browse(&mut bench, "", root());
    assert!(bench.has("folder-0"));
    bench.click("show-as-0");
    assert!(bench.has("photo-3") && !bench.has("folder-0"));
}

#[test]
fn folders_are_entered_and_left() {
    let mut bench = browsing();

    bench.click("folder-1");
    assert!(bench.has("photo-1"));
    browse(&mut bench, "2025", contents(&[("cats", 4)], &[3]));
    assert!(bench.has("photo-3") && !bench.has("photo-1"));
    bench.click("folder-0");
    browse(&mut bench, "2025/cats", contents(&[], &[4]));
    assert_eq!(folder(&bench), Path::new("2025/cats"));
    assert!(bench.shows("Library 1") && bench.shows("2025") && bench.shows("cats"));

    bench.press(Key::Backspace);
    browse(&mut bench, "2025", contents(&[("cats", 4)], &[3]));
    assert!(is_focused(&bench, "folder-0"));
    bench.click("parent-0");
    browse(&mut bench, "", root());
    assert!(is_focused(&bench, "folder-1"));

    bench.press(Key::Backspace);
    assert_eq!(bench.waiting_requests(), []);
}

#[test]
fn a_deep_folder_keeps_its_name_and_a_way_up_in_a_small_window() {
    let screen = Screen {
        size: MIN_SIZE,
        ..USUAL
    };
    let mut bench = Bench::new(screen, snapshot(photos(9, 3)));
    show_folders(&mut bench);
    for folder in ["2024", "2024/cats", "2024/cats/at the lake"] {
        bench.click("folder-0");
        let inside = ["cats", "at the lake", "b"];
        let next = inside[folder.matches('/').count()];
        browse(&mut bench, folder, contents(&[(next, 5)], &[]));
    }

    assert!(bench.shows("at the lake") && bench.shows("…"));
    bench.click("parent-0");
    browse(
        &mut bench,
        "2024/cats",
        contents(&[("at the lake", 5)], &[]),
    );
    assert!(bench.shows("1 folder"));
}

#[test]
fn the_library_in_the_sidebar_leads_back_to_its_top() {
    let mut bench = browsing();
    bench.click("folder-1");
    browse(&mut bench, "2025", contents(&[], &[3]));

    bench.click("go-library-1");
    browse(&mut bench, "", root());
    assert_eq!(folder(&bench), Path::new(""));
}

#[test]
fn only_the_folder_opened_last_is_shown() {
    let mut bench = browsing();
    bench.click("folder-0");
    bench.click("folder-1");
    bench.request();
    bench.answer(Ok(Response::Browsed(contents(&[], &[5]))));
    assert!(!bench.has("photo-5"));
    browse(&mut bench, "2025", contents(&[], &[3]));
    assert!(bench.has("photo-3"));

    bench.press(Key::Backspace);
    bench.click("go-photos");
    browse(&mut bench, "", root());
    assert_eq!(bench.rt.state.route, Route::Photos);
    assert!(bench.has("photo-5"));
}

#[test]
fn a_folder_follows_what_changes_in_it() {
    let mut bench = browsing();
    bench.click("folder-1");
    browse(&mut bench, "2025", contents(&[], &[3]));
    bench.wait_seconds(2.0);

    bench.tell(Event::Items(Change {
        upserted: vec![photo(20, 1, 0)],
        removed: Vec::new(),
    }));
    browse(&mut bench, "2025", contents(&[], &[3, 20]));
    assert!(bench.has("photo-20"));

    bench.tell(Event::Moved(LIBRARY));
    assert_eq!(bench.waiting_requests(), []);
    bench.wait_seconds(2.0);
    browse(&mut bench, "2025", Contents::default());
    browse(&mut bench, "", root());
    assert!(bench.has("folder-1"));
}

#[test]
fn a_new_connection_asks_for_the_folder_again() {
    let mut bench = browsing();
    bench.click("folder-1");
    bench.request();
    bench.tell(Event::Snapshot(Box::new(snapshot(photos(9, 3)))));

    browse(&mut bench, "", root());
    assert!(bench.has("folder-1"));
}

#[test]
fn the_viewer_stays_within_the_folder() {
    let mut bench = browsing();
    bench.click("photo-2");
    bench.press(Key::Right);
    assert!(bench.has("viewed-2"));
    bench.press(Key::Left);
    assert!(bench.has("viewed-1"));
}

#[test]
fn a_photo_is_shown_in_its_folder() {
    let mut bench = usual(900, 3);
    bench.click("photo-4");
    bench.click("viewer-info");
    bench.reveal("show-in-folder");
    bench.click("show-in-folder");
    let asked = bench.waiting_requests();
    assert!(asked.contains(&Request::FindFolder(ItemId(4))), "{asked:?}");

    let far = Target::Item(ItemId(850));
    bench.rt.update(move |state, tx| state.open_viewer(far, tx));
    bench.waiting_requests();
    bench.rt.state.show_in_folder(&photo(850, 1, 0));
    assert_eq!(bench.request(), Request::FindFolder(ItemId(850)));
    bench.answer(Ok(Response::FolderFound(PathBuf::from("2025"))));
    let everything: Vec<_> = (1..=900).collect();
    browse(&mut bench, "2025", contents(&[], &everything));

    assert!(!bench.has("viewer"));
    assert_eq!(bench.rt.state.route, Route::Library(LIBRARY));
    assert!(is_focused(&bench, "photo-850"));
}

#[test]
fn an_unplugged_drive_shows_no_folders() {
    let mut bench = browsing();
    bench.tell(Event::Libraries(vec![library(1, Presence::Offline)]));

    assert!(!bench.has("folder-0") && !bench.has("photo-1"));
    assert!(bench.shows("Library 1"));
}

#[test]
fn arrow_keys_walk_through_folders_and_photos() {
    let mut bench = browsing();
    bench.click("folder-0");
    browse(
        &mut bench,
        "2024",
        contents(&[("lake", 5), ("sea", 3)], &[1, 2]),
    );

    bench.press(Key::Down);
    assert!(is_focused(&bench, "folder-0"));
    bench.press(Key::Right);
    assert!(is_focused(&bench, "folder-1"));
    bench.press(Key::Right);
    assert!(is_focused(&bench, "photo-1"));
    bench.press(Key::Up);
    assert!(is_focused(&bench, "folder-0"));
    bench.press(Key::Enter);
    browse(&mut bench, "2024/lake", contents(&[], &[5]));
    assert!(bench.has("photo-5"));
}

#[test]
fn a_folder_left_far_down_is_still_in_view() {
    let mut bench = usual(9, 3);
    bench.click("go-library-1");
    bench.click("show-as-1");
    let names: Vec<_> = (0..200).map(|index| format!("trip {index}")).collect();
    let folders: Vec<_> = names.iter().map(|name| (name.as_str(), 5)).collect();
    browse(&mut bench, "", contents(&folders, &[1, 2]));
    assert!(bench.has("folder-0") && !bench.has("folder-150"));

    bench.rt.update(|state, tx| state.scroll.jump(5500.0, tx));
    bench.settle();
    bench.click("folder-150");
    browse(&mut bench, "trip 150", contents(&[], &[5]));
    bench.press(Key::Backspace);
    browse(&mut bench, "", contents(&folders, &[1, 2]));
    assert!(is_focused(&bench, "folder-150"));
}

#[test]
fn an_older_answer_does_not_hide_the_newest() {
    let mut bench = browsing();
    bench.click("folder-0");
    bench.request();
    bench.tell(Event::Items(Change {
        upserted: vec![photo(20, 1, 0)],
        removed: Vec::new(),
    }));
    bench.click("folder-0");
    bench.answer(Ok(Response::Browsed(contents(&[], &[5]))));
    browse(&mut bench, "2024", contents(&[], &[5, 20]));

    assert!(bench.has("photo-20"));
}

#[test]
fn the_library_in_the_sidebar_stops_a_folder_from_opening() {
    let mut bench = browsing();
    bench.click("folder-0");
    bench.request();
    bench.click("go-library-1");
    bench.answer(Ok(Response::Browsed(contents(&[], &[5]))));
    browse(&mut bench, "", root());

    assert_eq!(folder(&bench), Path::new(""));
}

#[test]
fn a_folder_that_failed_to_open_can_be_opened_again() {
    let mut bench = usual(9, 3);
    bench.click("go-library-1");
    bench.click("show-as-1");
    bench.request();
    bench.answer(Err(Problem::Unexpected));
    bench.click("go-library-1");
    browse(&mut bench, "", root());

    assert!(bench.has("folder-0"));
}

#[test]
fn a_late_folder_does_not_pull_anyone_back() {
    let mut bench = usual(9, 3);
    bench.click("photo-4");
    bench.waiting_requests();
    bench.rt.state.show_in_folder(&photo(4, 1, 0));
    bench.request();
    bench.press(Key::Escape);
    bench.click("go-albums");
    bench.answer(Ok(Response::FolderFound(PathBuf::from("2025"))));

    assert_eq!(bench.rt.state.route, Route::Albums);
    assert_eq!(bench.waiting_requests(), []);
}

#[test]
fn folders_keep_their_place_when_the_window_changes() {
    let mut bench = usual(9, 3);
    bench.click("go-library-1");
    bench.click("show-as-1");
    let names: Vec<_> = (0..1000).map(|index| format!("trip {index}")).collect();
    let folders: Vec<_> = names.iter().map(|name| (name.as_str(), 5)).collect();
    browse(&mut bench, "", contents(&folders, &[]));
    bench.rt.update(|state, tx| state.scroll.jump(12_000.0, tx));
    bench.settle();
    let Some(Spot::Folder(first)) = bench.rt.state.first_in_view() else {
        panic!("no folder is in view");
    };

    bench.click("toggle-sidebar");
    assert!(bench.has(&format!("folder-{first}")));
    let now = bench.element(&format!("folder-{first}")).unwrap().rect;
    assert!(now[1] + now[3] > 0.0 && now[1] < SIZE.1 / 2.0, "{now:?}");
}
