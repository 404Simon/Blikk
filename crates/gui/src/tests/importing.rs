use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use blikk_core::import::{
    AlbumChoice, Copying, Device, Folder, Import, LeftOut, Shot, ShotId, ShotKind, ShotState,
    Source, Stage,
};
use blikk_core::item::{AlbumId, LibraryId, LocalTime, Presence, Size};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Copy, Event, Opened, Request, Response, Snapshot};
use blikk_core::scanned::Scanned;
use rune::a11y::{Role, Toggled};
use rune::{FileDialogKind, Key, Mods};

use super::bench::{Bench, START, Screen, USUAL, library, photos, snapshot};
use super::{all_problems, drive};
use crate::drives::source_of;
use crate::state::Route;

const ROOT: &str = "/home/ada/Pictures";

fn camera() -> Source {
    source_of(&drive("CANON"))
}

fn import(stage: Stage) -> Import {
    Import {
        source: camera(),
        library: LibraryId(1),
        stage,
        copying: None,
        copied: 0,
        failed: 0,
        left_over: 0,
        scanned: Scanned::everything(),
        left_out: LeftOut::default(),
    }
}

fn phone(stage: Stage) -> Import {
    let device = Device::Android {
        id: "pixel".to_owned(),
    };
    Import {
        scanned: Scanned::usual(&device),
        source: Source {
            device,
            name: "Pixel".to_owned(),
        },
        ..import(stage)
    }
}

fn answer_folders(bench: &mut Bench, parent: &str, folders: &[&str]) {
    assert_eq!(order(bench), Request::Folders(parent.into()));
    let folders = folders.iter().map(PathBuf::from).collect();
    bench.answer(Ok(Response::Folders(folders)));
}

fn shot(id: u32, state: ShotState) -> Shot {
    Shot {
        id: ShotId(id),
        kind: match id % 3 {
            0 => ShotKind::Photo,
            1 => ShotKind::Live,
            _ => ShotKind::Video,
        },
        taken: LocalTime(START - i64::from(id)),
        bytes: 1_000_000,
        state,
    }
}

fn shots() -> Vec<Shot> {
    let mut shots: Vec<_> = (0..6).map(|id| shot(id, ShotState::New)).collect();
    shots.extend([
        shot(6, ShotState::Known),
        shot(7, ShotState::Waiting),
        shot(8, ShotState::Copied),
        shot(9, ShotState::Failed(Problem::Unreadable)),
    ]);
    shots
}

fn with_camera() -> Snapshot {
    Snapshot {
        sources: vec![camera()],
        new_drives: vec![drive("CANON")],
        ..snapshot(photos(3, 3))
    }
}

fn order(bench: &mut Bench) -> Request {
    loop {
        let request = bench.request();
        if !matches!(request, Request::Preview(_)) {
            return request;
        }
    }
}

fn open_at(screen: Screen) -> Bench {
    let mut bench = Bench::new(screen, with_camera());
    bench.click("go-source-0");
    assert_eq!(
        order(&mut bench),
        Request::OpenImport {
            device: camera().device,
            library: LibraryId(1),
        }
    );
    bench.tell(Event::Import(Some(import(Stage::Connecting))));
    bench.answer(Ok(Response::Done));
    bench
}

fn listed_at(screen: Screen) -> Bench {
    let mut bench = open_at(screen);
    bench.tell(Event::Shots(shots()));
    bench.tell(Event::Import(Some(import(Stage::Ready))));
    bench
}

fn listed() -> Bench {
    listed_at(USUAL)
}

fn choose_folder(bench: &mut Bench, folder: &str) {
    assert_eq!(order(bench), Request::Locate(LibraryId(1)));
    bench.answer(Ok(Response::Located(ROOT.into())));
    let (kind, options) = bench.rt.file_dialog().unwrap();
    assert_eq!(kind, FileDialogKind::Folder);
    assert!(options.directory.as_ref().unwrap().starts_with(ROOT));
    let chosen = Path::new(ROOT).join(folder);
    bench.rt.resolve_file_dialog(Some(chosen.clone())).unwrap();
    bench.settle();
    let request = Request::ChooseFolder {
        library: LibraryId(1),
        folder: chosen,
    };
    assert_eq!(order(bench), request);
}

fn chosen_folder(folder: &str) -> Folder {
    PathBuf::from(folder).try_into().unwrap()
}

fn copy_of(bench: &mut Bench) -> Copy {
    let Request::Copy(copy) = order(bench) else {
        panic!("nothing was copied");
    };
    copy
}

fn ids(ids: impl IntoIterator<Item = u32>) -> Vec<ShotId> {
    ids.into_iter().map(ShotId).collect()
}

fn left_out() -> LeftOut {
    let kinds = [("CTG", 2), ("CRW", 1200), ("XML", 3), ("", 1), ("TXT", 1)];
    LeftOut {
        kinds: kinds.map(|(kind, count)| (kind.to_owned(), count)).into(),
        only_in_icloud: 1204,
        unreadable: vec!["lost+found".into(), "private".into()],
    }
}

fn missing() -> Vec<ShotId> {
    ids((0..6).chain([9]))
}

#[test]
fn every_step_of_an_import_is_accessible_and_fits_the_window() {
    let problems = all_problems(|screen, check| {
        let mut bench = open_at(screen);
        check(&bench, "connecting");
        bench.tell(Event::Import(Some(import(Stage::Locked))));
        check(&bench, "locked");
        bench.tell(Event::Import(Some(import(Stage::Silent))));
        check(&bench, "silent");
        bench.tell(Event::Import(Some(import(Stage::Listing { found: 1200 }))));
        check(&bench, "listing");
        let comparing = Stage::Comparing {
            done: 1200,
            total: 4800,
        };
        bench.tell(Event::Import(Some(import(comparing))));
        check(&bench, "comparing");
        bench.tell(Event::Shots(shots()));
        bench.tell(Event::Import(Some(import(Stage::Ready))));
        check(&bench, "shots");
        bench.click("toggle-known");
        check(&bench, "known shots");
        view(&mut bench, 0);
        bench.answer(Ok(arriving(3_000_000)));
        check(&bench, "opening a shot");
        assert_eq!(opened_shot(&mut bench), Some(0));
        bench.press(Key::Escape);
        bench.click("import-all");
        check(&bench, "import dialog");
        bench.click("one-folder");
        choose_folder(&mut bench, "Trips/Norway");
        bench.answer(Ok(Response::FolderChosen(chosen_folder("Trips/Norway"))));
        bench.reveal("to-album");
        bench.click("to-album");
        check(&bench, "folder and album");
        bench.press(Key::Escape);
        check(&bench, "chosen shots");
        bench.click("folders-open");
        check(&bench, "folders of a slow device");
        answer_folders(&mut bench, "", &["DCIM", "Movies"]);
        bench.click("unfold-DCIM");
        answer_folders(&mut bench, "DCIM", &["DCIM/Camera", "DCIM/Screenshots"]);
        bench.click("folder-DCIM/Screenshots");
        check(&bench, "folders");
        bench.press(Key::Escape);

        let copying = Copying {
            done: 1200,
            total: 4800,
            done_bytes: 3_000_000_000,
            total_bytes: 12_000_000_000,
        };
        for (what, notice) in [
            (
                "copying",
                Import {
                    copying: Some(copying),
                    ..import(Stage::Ready)
                },
            ),
            (
                "left over",
                Import {
                    left_over: 1200,
                    ..import(Stage::Ready)
                },
            ),
            (
                "left out",
                Import {
                    left_out: left_out(),
                    ..import(Stage::Ready)
                },
            ),
            (
                "done with files left out",
                Import {
                    copied: 1200,
                    failed: 3,
                    left_out: left_out(),
                    ..import(Stage::Ready)
                },
            ),
        ] {
            bench.tell(Event::Import(Some(notice)));
            check(&bench, what);
        }
        bench.tell(Event::Shots(Vec::new()));
        check(&bench, "nothing new");
        bench.tell(Event::Import(Some(phone(Stage::Ready))));
        check(&bench, "nothing in the chosen folders");
        bench.tell(Event::Import(Some(import(Stage::Failed(
            Problem::Disconnected,
        )))));
        check(&bench, "failed");
    });
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn a_new_drive_leads_to_its_import() {
    let mut bench = Bench::new(USUAL, with_camera());
    bench.click("drive-import");

    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
    assert_eq!(bench.rt.state.route, Route::Import);
    assert!(!bench.has("drive"));
}

#[test]
fn a_locked_phone_says_what_to_do_on_it() {
    let pixel = Device::Android {
        id: "18d1:1".to_owned(),
    };
    let iphone = Device::Iphone {
        udid: "00008110".to_owned(),
    };
    for (device, hint) in [(pixel, "“File transfer”"), (iphone, "“Trust”")] {
        let phone = Source {
            device: device.clone(),
            name: "My phone".to_owned(),
        };
        let mut bench = Bench::new(
            USUAL,
            Snapshot {
                sources: vec![phone.clone()],
                ..snapshot(photos(3, 3))
            },
        );
        bench.click("go-source-0");
        let library = LibraryId(1);
        assert_eq!(order(&mut bench), Request::OpenImport { device, library });
        let locked = Import {
            source: phone,
            ..import(Stage::Locked)
        };
        bench.tell(Event::Import(Some(locked)));
        bench.answer(Ok(Response::Done));

        assert!(bench.shows("Unlock My phone"));
        assert!(bench.shows(hint), "{hint}");
    }
}

#[test]
fn an_import_is_opened_again_when_the_service_comes_back() {
    let mut bench = listed();
    bench.tell(Event::Sources(Vec::new()));
    let lost = Stage::Failed(Problem::Disconnected);
    bench.tell(Event::Import(Some(import(lost))));

    bench.tell(Event::Snapshot(Box::new(with_camera())));
    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
    assert_eq!(bench.rt.state.route, Route::Import);
}

#[test]
fn an_import_the_service_forgot_is_opened_again() {
    let mut bench = listed();

    bench.tell(Event::Snapshot(Box::new(with_camera())));
    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
    assert_eq!(bench.rt.state.route, Route::Import);
}

#[test]
fn an_import_the_service_forgot_waits_for_its_device() {
    let mut bench = listed();

    bench.tell(Event::Snapshot(Box::new(snapshot(photos(3, 3)))));
    assert!(bench.has("connect-again"));
    bench.tell(Event::Sources(vec![camera()]));

    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
}

#[test]
fn an_import_the_service_forgot_out_of_sight_is_announced() {
    let mut bench = listed();
    bench.click("go-photos");

    bench.tell(Event::Snapshot(Box::new(with_camera())));

    assert!(bench.shows("The device is not connected"));
    assert_eq!(bench.rt.state.route, Route::Photos);
}

#[test]
fn every_wait_shows_that_it_goes_on() {
    let mut bench = open_at(USUAL);
    for (stage, share) in [
        (Stage::Connecting, None),
        (Stage::Listing { found: 3 }, None),
        (Stage::Comparing { done: 1, total: 4 }, Some(0.25)),
    ] {
        bench.tell(Event::Import(Some(import(stage))));
        let tree = bench.rt.accessibility_tree();
        let mut nodes = tree.nodes.iter().map(|(_, node)| node);
        let bar = nodes.find(|node| node.role() == Role::ProgressIndicator);
        assert_eq!(bar.unwrap().numeric_value(), share);
    }
}

#[test]
fn a_silent_phone_has_to_be_connected_again() {
    let mut bench = open_at(USUAL);

    bench.tell(Event::Import(Some(import(Stage::Silent))));

    assert!(bench.shows("CANON does not answer") && bench.shows("connect it again"));
}

#[test]
fn a_device_that_is_connected_as_told_is_opened() {
    let mut bench = Bench::new(USUAL, snapshot(photos(3, 3)));
    bench.click("go-connect");
    assert!(bench.shows("“File transfer”") && bench.shows("“Trust”"));

    bench.tell(Event::Sources(vec![camera()]));

    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
    assert_eq!(bench.rt.state.route, Route::Import);
}

#[test]
fn a_device_does_not_interrupt_another_page() {
    let mut bench = Bench::new(USUAL, snapshot(photos(3, 3)));

    bench.tell(Event::Sources(vec![camera()]));

    assert_eq!(bench.rt.state.route, Route::Photos);
}

#[test]
fn an_import_goes_on_when_its_device_is_back() {
    let mut bench = listed();
    let lost = Stage::Failed(Problem::Disconnected);
    bench.tell(Event::Sources(Vec::new()));
    bench.tell(Event::Import(Some(import(lost))));
    assert!(bench.has("connect-again") && !bench.has("try-again"));

    bench.tell(Event::Sources(vec![camera()]));

    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
}

#[test]
fn a_drive_is_not_offered_while_it_is_imported_from() {
    let bench = listed();
    assert!(!bench.has("drive"));
}

#[test]
fn a_drive_is_not_imported_into_itself() {
    let volume = drive("CANON").volume;
    let mut on_camera = library(1, Presence::Online);
    on_camera.place = blikk_core::item::Place::Drive {
        volume,
        folder: PathBuf::from("DCIM"),
    };
    let mut bench = Bench::new(
        USUAL,
        Snapshot {
            libraries: vec![on_camera],
            ..with_camera()
        },
    );
    assert!(!bench.has("drive-import"));
    bench.click("go-source-0");

    assert_eq!(bench.rt.state.route, Route::Photos);
    assert!(bench.shows("Add a folder for your photos first"));
}

#[test]
fn an_import_that_cannot_be_opened_leads_back() {
    let mut bench = Bench::new(USUAL, with_camera());
    bench.click("go-source-0");
    order(&mut bench);
    bench.answer(Err(Problem::LibraryOffline));

    assert_eq!(bench.rt.state.route, Route::Photos);
    assert!(bench.shows("Connect the drive of this library first"));
}

#[test]
fn everything_missing_goes_into_a_folder_for_each_day() {
    let mut bench = listed();
    bench.click("import-all");
    bench.press(Key::Enter);

    let copy = copy_of(&mut bench);
    assert_eq!(copy.shots, missing());
    assert_eq!((copy.folder, copy.album), (None, None));
    bench.answer(Ok(Response::Done));
    let waiting = missing().into_iter().map(|id| (id, ShotState::Waiting));
    bench.tell(Event::ShotStates(waiting.collect()));
    assert!(!bench.has("selection-bar"));
    assert!(!bench.has("import-all"));
}

#[test]
fn what_was_imported_makes_room_for_what_is_still_missing() {
    let mut bench = listed();
    assert!(bench.shows("8 not imported yet"));
    for (chosen, left) in [
        ([1, 2], "6 not imported yet"),
        ([0, 5], "4 not imported yet"),
    ] {
        bench.click(&format!("check-{}", chosen[0]));
        bench.click(&format!("shot-{}", chosen[1]));
        bench.click("import-selected");
        bench.click("one-folder");
        choose_folder(&mut bench, "Cat");
        bench.answer(Ok(Response::FolderChosen(chosen_folder("Cat"))));
        bench.click("confirm");
        assert_eq!(copy_of(&mut bench).shots, ids(chosen));
        bench.answer(Ok(Response::Done));
        for state in [ShotState::Waiting, ShotState::Copied] {
            let is_copied = state == ShotState::Copied;
            let states = ids(chosen).into_iter().map(|id| (id, state.clone()));
            bench.tell(Event::ShotStates(states.collect()));
            assert_eq!(bench.shows(left), is_copied);
            assert!(!bench.has("selection-bar"));
            assert!(!bench.has(&format!("shot-{}", chosen[0])));
        }
    }
    assert!(bench.has("shot-3") && bench.has("shot-4"));
}

#[test]
fn a_shot_that_was_not_copied_comes_back() {
    let mut bench = listed();
    for state in [ShotState::New, ShotState::Failed(Problem::Damaged)] {
        bench.tell(Event::ShotStates(vec![(ShotId(3), ShotState::Waiting)]));
        assert!(!bench.has("shot-3"));
        bench.tell(Event::ShotStates(vec![(ShotId(3), state)]));
        assert!(bench.has("shot-3"));
    }
}

#[test]
fn nothing_is_called_imported_before_it_is_copied() {
    let mut bench = listed();
    let all = |state: &ShotState| {
        ids(0..10)
            .into_iter()
            .map(|id| (id, state.clone()))
            .collect()
    };
    bench.tell(Event::ShotStates(all(&ShotState::Waiting)));
    assert!(bench.shows("Keep CANON connected until everything is copied."));
    bench.tell(Event::ShotStates(all(&ShotState::Copied)));
    assert!(bench.shows("Every photo and video on CANON is already imported."));
}

#[test]
fn chosen_shots_go_into_a_picked_folder_and_a_new_album() {
    let mut bench = listed();
    bench.click("check-4");
    bench.click("shot-2");
    assert!(bench.shows("2 selected, 2.0 MB"));
    bench.click("import-selected");
    bench.click("one-folder");
    choose_folder(&mut bench, "Trips/Oslo");
    bench.answer(Ok(Response::FolderChosen(chosen_folder("Trips/Oslo"))));
    assert!(bench.shows("Library 1/Trips/Oslo"));
    bench.click("to-album");
    bench.write("Oslo");
    assert!(bench.shows("Creates a new album"));
    bench.click("confirm");

    let copy = copy_of(&mut bench);
    assert_eq!(copy.shots, ids([2, 4]));
    assert_eq!(copy.folder, Some(chosen_folder("Trips/Oslo")));
    assert_eq!(copy.album, Some(AlbumChoice::New("Oslo".to_owned())));
}

#[test]
fn a_refused_or_cancelled_folder_changes_nothing() {
    let mut bench = listed();
    bench.click("import-all");
    bench.click("one-folder");
    choose_folder(&mut bench, "../elsewhere");
    bench.answer(Err(Problem::FolderOutside));
    assert!(bench.shows("This folder is not in the library"));

    bench.click("one-folder");
    assert_eq!(order(&mut bench), Request::Locate(LibraryId(1)));
    bench.answer(Ok(Response::Located(ROOT.into())));
    bench.rt.resolve_file_dialog(None).unwrap();
    bench.settle();
    bench.click("confirm");
    assert_eq!(copy_of(&mut bench).folder, None);
}

#[test]
fn another_folder_or_none_can_be_picked_later() {
    let mut bench = listed();
    bench.click("import-all");
    for folder in ["Trips/Rome", "Trips/Norway"] {
        bench.click("one-folder");
        choose_folder(&mut bench, folder);
        bench.answer(Ok(Response::FolderChosen(chosen_folder(folder))));
        assert!(bench.shows(folder));
    }
    bench.click("by-day");
    bench.click("confirm");
    assert_eq!(copy_of(&mut bench).folder, None);
}

#[test]
fn an_album_that_exists_can_be_picked() {
    let mut bench = listed();
    bench.click("import-all");
    bench.click("to-album");
    assert!(bench.element("confirm").unwrap().disabled);
    bench.click("import-into-2");
    assert!(bench.shows("They join the photos in this album"));
    bench.click("confirm");
    assert_eq!(
        copy_of(&mut bench).album,
        Some(AlbumChoice::Existing(AlbumId(2)))
    );
}

#[test]
fn only_what_is_missing_can_be_chosen() {
    let mut bench = listed();
    assert!(!bench.has("shot-6"));
    bench.click("toggle-known");
    assert!(bench.has("shot-6"));

    bench.click("shot-6");
    bench.click("shot-7");
    bench.click("shot-8");
    assert!(!bench.has("selection-bar"));
    bench.click("shot-9");
    assert!(bench.shows("1 selected"));
    bench.press(Key::Escape);
    assert!(!bench.has("selection-bar"));

    bench.press_with(Key::Command('a'), Mods::CMD);
    assert!(bench.shows("7 selected"));
}

#[test]
fn a_running_import_shows_its_progress_and_can_be_stopped() {
    let mut bench = listed();
    let copying = Copying {
        done: 2,
        total: 5,
        done_bytes: 2_000_000,
        total_bytes: 5_000_000,
    };
    bench.tell(Event::Import(Some(Import {
        copying: Some(copying),
        ..import(Stage::Ready)
    })));
    assert!(bench.shows("Copying 2 of 5, 2.0 MB of 5.0 MB"));
    bench.click("stop-copying");
    assert_eq!(order(&mut bench), Request::StopCopying);

    bench.click("go-photos");
    assert_eq!(order(&mut bench), Request::LeaveImport);
    assert!(bench.shows("2 of 5"));
}

#[test]
fn an_interrupted_import_is_continued_or_discarded() {
    let mut bench = listed();
    bench.tell(Event::Import(Some(Import {
        left_over: 4,
        ..import(Stage::Ready)
    })));
    assert!(bench.shows("The last import stopped with 4 items left"));
    bench.click("continue-copying");
    assert_eq!(order(&mut bench), Request::ContinueCopying);
    bench.click("forget-left-over");
    assert_eq!(order(&mut bench), Request::StopCopying);
}

#[test]
fn an_unplugged_camera_closes_the_dialog_and_can_be_tried_again() {
    let mut bench = listed();
    bench.click("import-all");
    bench.tell(Event::Import(Some(import(Stage::Failed(
        Problem::Disconnected,
    )))));
    bench.tell(Event::Shots(Vec::new()));
    assert!(!bench.has("import-form"));
    assert!(!bench.has("selection-bar"));
    assert!(bench.shows("The device is not connected"));

    bench.click("try-again");
    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
}

#[test]
fn an_import_that_ends_out_of_sight_is_announced() {
    let mut bench = listed();
    bench.click("go-photos");
    bench.tell(Event::Import(Some(Import {
        copied: 6,
        ..import(Stage::Closed)
    })));
    assert!(bench.shows("The import from CANON is done, 6 copied"));
}

#[test]
fn an_import_that_ends_in_sight_leads_back() {
    let mut bench = listed();
    bench.tell(Event::Import(Some(Import {
        copied: 6,
        failed: 3,
        ..import(Stage::Closed)
    })));
    assert_eq!(bench.rt.state.route, Route::Photos);
    assert!(bench.shows("The import from CANON is done, 6 copied, 3 could not be copied"));
}

#[test]
fn an_import_that_closed_while_the_service_was_away_leads_back() {
    let mut bench = listed();
    bench.tell(Event::Snapshot(Box::new(Snapshot {
        import: Some(import(Stage::Closed)),
        ..with_camera()
    })));
    assert_eq!(bench.rt.state.route, Route::Photos);
}

#[test]
fn only_the_newest_opening_counts() {
    let mut bench = Bench::new(
        USUAL,
        Snapshot {
            sources: vec![camera(), source_of(&drive("SANDISK"))],
            ..with_camera()
        },
    );
    bench.click("go-source-0");
    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
    bench.click("go-source-1");
    bench.answer(Err(Problem::LibraryOffline));

    assert_eq!(bench.rt.state.route, Route::Import);
    assert!(bench.shows("Connecting to SANDISK"));
    assert!(!bench.shows("Connect the drive of this library first"));
}

#[test]
fn a_refused_import_keeps_every_choice() {
    let mut bench = listed();
    bench.click("import-all");
    bench.click("one-folder");
    choose_folder(&mut bench, "Cat");
    bench.answer(Ok(Response::FolderChosen(chosen_folder("Cat"))));
    bench.click("confirm");
    let first = copy_of(&mut bench);
    bench.answer(Err(Problem::MissingSpace { bytes: 5_000_000 }));
    assert!(bench.shows("no space for this, 5.0 MB are missing"));
    assert!(bench.shows("Library 1/Cat"));

    bench.click("confirm");
    assert_eq!(copy_of(&mut bench), first);
}

#[test]
fn a_refused_import_is_not_offered_for_another_listing() {
    let mut bench = listed();
    bench.click("import-all");
    bench.click("confirm");
    copy_of(&mut bench);
    bench.tell(Event::Shots(shots()));
    bench.answer(Err(Problem::NoImport));
    assert!(!bench.has("import-form"));
}

#[test]
fn an_empty_card_is_not_called_imported() {
    let mut bench = open_at(USUAL);
    bench.tell(Event::Shots(Vec::new()));
    bench.tell(Event::Import(Some(import(Stage::Ready))));
    assert!(bench.shows("There are no photos or videos on CANON."));
}

#[test]
fn photos_that_are_missing_are_never_called_imported() {
    let in_icloud = LeftOut {
        only_in_icloud: 3,
        ..LeftOut::default()
    };
    let unreadable = LeftOut {
        unreadable: vec!["DCIM/100APPLE".into()],
        ..LeftOut::default()
    };
    for left_out in [in_icloud, unreadable] {
        let mut bench = open_at(USUAL);
        bench.tell(Event::Shots(Vec::new()));
        bench.tell(Event::Import(Some(Import {
            left_out,
            ..import(Stage::Ready)
        })));
        assert!(bench.shows("Blikk could not read any photos or videos on CANON."));
        bench.tell(Event::Shots(vec![shot(0, ShotState::Known)]));
        assert!(bench.shows("Not everything is imported"));
        assert!(!bench.shows("Every photo and video on CANON is already imported."));
    }
}

#[test]
fn files_that_are_left_out_are_named_even_after_copying() {
    let mut bench = listed();
    bench.tell(Event::Import(Some(Import {
        copied: 5,
        left_out: left_out(),
        ..import(Stage::Ready)
    })));
    assert!(bench.shows("5 items copied to “Library 1”"));
    for line in [
        "1,204 only in iCloud, open them on the phone to download them",
        "Could not read lost+found and 1 more",
        "Files not shown: 1,200 CRW, 3 XML, 2 CTG, 1 without an extension, 1 more",
    ] {
        assert!(bench.shows(line), "{line}");
    }
}

#[test]
fn files_blikk_cannot_open_are_never_called_imported() {
    let mut bench = open_at(USUAL);
    bench.tell(Event::Shots(vec![shot(0, ShotState::Known)]));
    bench.tell(Event::Import(Some(Import {
        left_out: LeftOut {
            kinds: [("CRW".to_owned(), 3)].into(),
            ..LeftOut::default()
        },
        ..import(Stage::Ready)
    })));
    assert!(bench.shows("Every photo and video on CANON that Blikk can open is already imported."));
}

#[test]
fn an_interrupted_import_waits_for_its_device() {
    let mut bench = listed();
    for stage in [Stage::Connecting, Stage::Failed(Problem::Disconnected)] {
        bench.tell(Event::Import(Some(Import {
            left_over: 4,
            ..import(stage)
        })));
        assert!(!bench.has("continue-copying"));
    }
}

#[test]
fn a_late_folder_never_replaces_a_newer_choice() {
    let mut bench = listed();
    bench.click("import-all");
    bench.click("one-folder");
    choose_folder(&mut bench, "Cat");
    bench.click("by-day");
    bench.answer(Ok(Response::FolderChosen(chosen_folder("Cat"))));
    assert!(!bench.shows("Library 1/Cat"));

    bench.click("confirm");
    assert_eq!(copy_of(&mut bench).folder, None);
}

#[test]
fn a_late_folder_never_reaches_another_dialog() {
    let mut bench = listed();
    bench.click("import-all");
    bench.click("one-folder");
    choose_folder(&mut bench, "Cat");
    bench.press(Key::Escape);
    bench.click("import-all");
    bench.answer(Ok(Response::FolderChosen(chosen_folder("Cat"))));
    assert!(!bench.shows("Library 1/Cat"));

    bench.click("confirm");
    assert_eq!(copy_of(&mut bench).folder, None);
}

#[test]
fn a_new_listing_starts_without_a_selection() {
    let mut bench = listed();
    bench.click("check-1");
    bench.tell(Event::Shots(shots()));
    assert!(!bench.has("selection-bar"));
    bench.rt.update(|state, _| {
        let crate::importing::Importing {
            selection, shown, ..
        } = &mut state.importing;
        selection.extend_to(shown, ShotId(4));
    });
    assert_eq!(bench.rt.state.importing.selection.len(), 1);
}

#[test]
fn arrow_keys_walk_through_the_shots() {
    let mut bench = listed();
    bench.click("toggle-known");
    bench.rt.update(|_, tx| tx.focus("shot-5", false));
    bench.settle();
    for id in 6..=9 {
        bench.press(Key::Right);
        let shot = bench.element(&format!("shot-{id}"));
        assert!(shot.is_some_and(|shot| shot.focused), "shot {id}");
        bench.press(Key::Text(" ".to_owned()));
    }
    assert!(bench.shows("1 selected"));
}

fn view(bench: &mut Bench, shot: u32) {
    bench.click(&format!("view-{shot}"));
    assert_eq!(opened_shot(bench), Some(shot));
}

fn opened_shot(bench: &mut Bench) -> Option<u32> {
    let requests = bench.waiting_requests();
    let mut shots = requests.into_iter().filter_map(|request| {
        if let Request::OpenShot(ShotId(shot)) = request {
            return Some(shot);
        }
        assert!(matches!(request, Request::Preview(_)), "{request:?}");
        None
    });
    let shot = shots.next();
    assert_eq!(shots.next(), None);
    shot
}

const fn arriving(done: u64) -> Response {
    Response::Arriving {
        done,
        total: 12_000_000,
    }
}

fn shot_opened(file: &Path, motion: Option<&Path>) -> Response {
    Response::ShotOpened {
        opened: Opened {
            file: file.to_owned(),
            display: file.to_owned(),
            motion: motion.map(Path::to_owned),
            bytes: 12_000_000,
        },
        size: Some(Size {
            width: 4000,
            height: 3000,
        }),
    }
}

#[test]
fn a_shot_is_looked_at_and_selected_before_it_is_imported() {
    let mut bench = listed();
    view(&mut bench, 0);
    assert!(bench.has("viewed-shot-0"));
    assert!(bench.rt.state.importing.selection.is_empty());

    for megabytes in [4, 8] {
        bench.answer(Ok(arriving(megabytes * 1_000_000)));
        assert!(bench.shows(&format!("Loading {megabytes}.0 MB of 12.0 MB")));
        assert_eq!(opened_shot(&mut bench), Some(0));
    }
    bench.answer(Ok(shot_opened(Path::new("/tmp/0.jpg"), None)));
    assert!(!bench.has("arriving"));
    assert!(!bench.has("play-live"));

    bench.click("viewer-select");
    bench.press(Key::Escape);
    assert!(!bench.has("viewer"));
    assert!(bench.element("shot-0").unwrap().focused);
    let selection = &bench.rt.state.importing.selection;
    assert!(selection.contains(ShotId(0)) && selection.len() == 1);
}

#[test]
fn neighbours_are_opened_after_the_shot_but_never_whole_videos() {
    let mut bench = listed();
    view(&mut bench, 1);
    let photo = Path::new("/tmp/1.jpg");
    bench.answer(Ok(shot_opened(photo, Some(Path::new("/tmp/1.mov")))));
    assert!(bench.has("play-live"));
    assert_eq!(opened_shot(&mut bench), Some(0));

    bench.press(Key::Right);
    assert!(bench.has("viewed-shot-2"));
    assert_eq!(opened_shot(&mut bench), Some(2));
}

#[test]
fn a_shot_that_is_left_is_not_loaded_any_further() {
    let mut bench = listed();
    view(&mut bench, 2);
    bench.press(Key::Escape);
    bench.answer(Ok(arriving(4_000_000)));

    assert!(!bench.has("viewer"));
    assert_eq!(opened_shot(&mut bench), None);
}

#[test]
fn a_video_on_a_phone_plays_once_it_is_there() {
    let mut bench = listed();
    let file = bench.video(0);
    view(&mut bench, 2);
    bench.answer(Ok(shot_opened(&file, None)));

    assert!(bench.shows("0:00 / 0:03"));
}

#[test]
fn the_keyboard_opens_the_shot_it_is_on() {
    let mut bench = listed();
    bench.rt.update(|_, tx| tx.focus("shot-0", false));
    bench.settle();
    bench.press(Key::Right);
    bench.press(Key::Enter);

    assert!(bench.has("viewed-shot-1"));
    assert!(bench.rt.state.importing.selection.is_empty());
}

#[test]
fn a_shot_closes_when_the_phone_is_gone() {
    let mut bench = listed();
    view(&mut bench, 0);
    bench.tell(Event::Shots(Vec::new()));
    bench.tell(Event::Import(Some(import(Stage::Failed(
        Problem::Disconnected,
    )))));

    assert!(!bench.has("viewer"));
}

#[test]
fn a_shot_that_cannot_be_opened_says_why() {
    let mut bench = listed();
    view(&mut bench, 0);
    bench.answer(Err(Problem::ComputerFull { bytes: 5_000_000 }));

    assert!(bench.shows("This computer has no space for the preview, 5.0 MB are missing"));
}

#[test]
fn previews_are_asked_for_a_few_at_once() {
    let mut bench = open_at(Screen {
        size: (2560.0, 1440.0),
        ..USUAL
    });
    let many = (0..5000).map(|id| shot(id, ShotState::New)).collect();
    bench.tell(Event::Shots(many));
    bench.tell(Event::Import(Some(import(Stage::Ready))));
    bench.settle();

    let asked = bench.waiting_requests();
    assert_eq!(asked.len(), 24);
    assert!(
        asked
            .iter()
            .all(|request| matches!(request, Request::Preview(_)))
    );
    bench.answer(Err(Problem::Unreadable));
    assert_eq!(bench.waiting_requests().len(), 1);
}

#[test]
fn a_day_with_imported_photos_is_selected_and_cleared() {
    let mut bench = listed();
    bench.click("toggle-known");
    bench.click("select-day-1");
    assert_eq!(
        bench.rt.state.importing.selection.len(),
        missing().len() - 1
    );
    bench.click("select-day-1");
    assert!(bench.rt.state.importing.selection.is_empty());
}

#[test]
fn a_device_that_is_already_connected_is_offered() {
    let mut bench = Bench::new(USUAL, with_camera());
    bench.click("go-connect");
    bench.click("connected-0");
    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
}

#[test]
fn a_device_that_arrives_while_the_service_restarts_is_opened() {
    let mut bench = Bench::new(USUAL, snapshot(photos(3, 3)));
    bench.click("go-connect");
    bench.tell(Event::Snapshot(Box::new(with_camera())));
    assert!(matches!(order(&mut bench), Request::OpenImport { .. }));
    assert_eq!(bench.rt.state.route, Route::Import);
}

#[test]
fn a_failed_import_closes_the_choice_of_its_library() {
    let mut snapshot = with_camera();
    snapshot.libraries.push(library(2, Presence::Online));
    let mut bench = Bench::new(USUAL, snapshot);
    bench.click("go-source-0");
    bench.tell(Event::Import(Some(import(Stage::Connecting))));
    bench.answer(Ok(Response::Done));
    bench.tell(Event::Shots(shots()));
    bench.tell(Event::Import(Some(import(Stage::Ready))));
    bench.click("choose-library");
    assert!(bench.has("library-choices"));

    bench.tell(Event::Import(Some(import(Stage::Failed(
        Problem::Disconnected,
    )))));
    assert!(!bench.has("library-choices"));
}

#[test]
fn a_refused_import_is_not_offered_for_another_selection() {
    let mut bench = listed();
    bench.click("check-0");
    bench.click("import-selected");
    bench.click("confirm");
    copy_of(&mut bench);
    bench.click("check-0");
    bench.click("check-2");
    bench.answer(Err(Problem::Full));

    assert!(!bench.has("import-form"));
    assert_eq!(bench.rt.state.importing.selection.len(), 1);
}

#[test]
fn a_listing_that_is_faster_than_the_answer_scrolls_to_its_end() {
    let end = |is_late: bool| {
        let mut bench = Bench::new(USUAL, with_camera());
        bench.click("go-source-0");
        order(&mut bench);
        bench.tell(Event::Import(Some(import(Stage::Connecting))));
        if !is_late {
            bench.answer(Ok(Response::Done));
        }
        let shots = (0..200).map(|id| shot(id, ShotState::New));
        bench.tell(Event::Shots(shots.collect()));
        bench.tell(Event::Import(Some(import(Stage::Ready))));
        if is_late {
            bench.answer(Ok(Response::Done));
        }
        bench.rt.state.scroll.point_at(1.0, 1.0).to_bits()
    };
    assert_eq!(end(true), end(false));
}

fn choosing_folders() -> Bench {
    let mut bench = listed();
    bench.tell(Event::Import(Some(phone(Stage::Ready))));
    bench.click("folders-open");
    answer_folders(&mut bench, "", &["Pictures", "DCIM", "android"]);
    answer_folders(&mut bench, "DCIM", &["DCIM/Camera", "DCIM/Screenshots"]);
    bench
}

fn checked(bench: &Bench, folder: &str) -> Option<Toggled> {
    let tree = bench.rt.accessibility_tree();
    let mut nodes = tree.nodes.iter().map(|(_, node)| node);
    nodes
        .find(|node| node.toggled().is_some() && node.label() == Some(folder))?
        .toggled()
}

#[test]
fn the_folders_of_a_phone_are_chosen_from_its_own() {
    let mut bench = choosing_folders();
    assert_eq!(checked(&bench, "All folders"), Some(Toggled::Mixed));
    assert_eq!(checked(&bench, "DCIM"), Some(Toggled::Mixed));
    assert_eq!(checked(&bench, "Camera"), Some(Toggled::True));
    assert_eq!(checked(&bench, "Screenshots"), Some(Toggled::False));
    assert_eq!(checked(&bench, "Pictures"), Some(Toggled::False));

    bench.click("unfold-Pictures");
    answer_folders(&mut bench, "Pictures", &["Pictures/Trip"]);
    bench.click("folder-Pictures/Trip");
    bench.click("folder-DCIM");
    assert_eq!(checked(&bench, "DCIM"), Some(Toggled::True));
    assert_eq!(checked(&bench, "Pictures"), Some(Toggled::Mixed));
    bench.click("confirm");

    let mut chosen = Scanned::default();
    chosen.set(Path::new("DCIM"), true);
    chosen.set(Path::new("Pictures/Trip"), true);
    assert_eq!(order(&mut bench), Request::Scan(chosen));
    assert!(!bench.has("dialog"));
}

#[test]
fn a_folder_the_phone_does_not_have_is_no_exception() {
    let mut bench = listed();
    bench.tell(Event::Import(Some(phone(Stage::Ready))));
    bench.click("folders-open");
    answer_folders(&mut bench, "", &["DCIM"]);
    answer_folders(&mut bench, "DCIM", &["DCIM/Camera"]);

    assert_eq!(checked(&bench, "DCIM"), Some(Toggled::True));
    assert!(!bench.has("unfold-"));
    bench.click("confirm");
    assert!(!bench.has("dialog"));
    assert_eq!(bench.waiting_requests(), []);
}

#[test]
fn folders_with_unreadable_names_are_told_apart() {
    let mut bench = listed();
    bench.tell(Event::Import(Some(phone(Stage::Ready))));
    bench.click("folders-open");
    let names = [b"bad\xfe", b"bad\xff"].map(|name| PathBuf::from(OsStr::from_bytes(name)));
    assert_eq!(order(&mut bench), Request::Folders(PathBuf::new()));
    bench.answer(Ok(Response::Folders(names.to_vec())));

    bench.click(r"folder-bad\xff");
    bench.click("confirm");

    let Request::Scan(chosen) = order(&mut bench) else {
        panic!("the choice was not sent");
    };
    let [other, chosen_one] = names;
    assert!(chosen.includes(&chosen_one) && !chosen.includes(&other));
}

#[test]
fn at_least_one_folder_has_to_be_chosen() {
    let mut bench = choosing_folders();
    bench.click("folder-");
    assert_eq!(checked(&bench, "android"), Some(Toggled::True));
    bench.click("folder-");
    assert_eq!(checked(&bench, "Camera"), Some(Toggled::False));
    bench.click("confirm");
    assert!(bench.has("dialog"));

    bench.click("folder-android");
    bench.click("confirm");
    let mut chosen = Scanned::default();
    chosen.set(Path::new("android"), true);
    assert_eq!(order(&mut bench), Request::Scan(chosen));
}

#[test]
fn folders_that_cannot_be_listed_can_be_tried_again() {
    let mut bench = choosing_folders();
    bench.click("unfold-android");
    assert_eq!(order(&mut bench), Request::Folders("android".into()));
    bench.answer(Err(Problem::Unreadable));
    bench.click("unfold-android");
    answer_folders(&mut bench, "android", &[]);
    assert!(!bench.has("unfold-android"));

    bench.tell(Event::Import(Some(phone(Stage::Failed(
        Problem::Disconnected,
    )))));
    assert!(!bench.has("dialog"));
}

#[test]
fn folders_are_chosen_between_copies_and_not_on_an_iphone() {
    let mut bench = listed();
    assert!(bench.has("folders-open"));
    let copying = Import {
        copying: Some(Copying::default()),
        ..phone(Stage::Ready)
    };
    bench.tell(Event::Import(Some(copying)));
    assert!(!bench.has("folders-open"));
    let iphone = Import {
        source: Source {
            device: Device::Iphone {
                udid: "iphone".to_owned(),
            },
            name: "iPhone".to_owned(),
        },
        ..import(Stage::Ready)
    };
    bench.tell(Event::Import(Some(iphone)));
    assert!(!bench.has("folders-open"));
}

#[test]
fn a_missing_codec_is_named_once() {
    let mut bench = open_at(USUAL);
    bench.tell(Event::Shots(shots()));
    bench.tell(Event::Import(Some(import(Stage::Ready))));
    assert!(matches!(bench.request(), Request::Preview(_)));
    bench.answer(Err(Problem::MissingCodec));
    assert!(bench.shows("“libav”"));

    bench.rt.state.toast = None;
    assert!(matches!(bench.request(), Request::Preview(_)));
    bench.answer(Err(Problem::MissingCodec));
    assert!(!bench.shows("“libav”"));
}
