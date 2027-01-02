#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the user of a library"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use blikk_core::item::{ItemId, Presence, Thumbnail};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Request, Response};

use crate::bench::{Bench, wait_until};

#[test]
fn an_added_library_appears_with_thumbnails_and_stays_untouched() {
    let bench = Bench::start();
    for shade in 0..30 {
        bench.photo(&format!("trip/{shade}.jpg"), shade);
    }
    let before = bench.contents();
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(30);

    for item in view.items() {
        let Thumbnail::Ready { version } = item.thumbnail else {
            panic!("no thumbnail for {item:?}");
        };
        assert!(bench.paths.thumbnail(item.id, version).exists());
    }
    assert_eq!(bench.contents(), before);
}

#[test]
fn changes_in_the_folder_show_up_on_their_own() {
    let bench = Bench::start();
    let first = bench.photo("a.jpg", 1);
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(1);
    let id = view.items()[0].id;

    bench.photo("new/b.jpg", 2);
    view.wait_for_thumbnails(2);

    fs::rename(&first, bench.pictures().join("new/c.jpg")).unwrap();
    fs::remove_file(bench.pictures().join("new/b.jpg")).unwrap();
    view.wait_for_thumbnails(1);
    assert_eq!(view.items()[0].id, id);
}

#[test]
fn a_library_is_browsed_by_folder() {
    let bench = Bench::start();
    bench.photo("2025/cats/a.jpg", 1);
    let mut view = bench.view();
    let library = bench.add_library(&view);
    view.wait_for_thumbnails(1);
    let id = view.items()[0].id;
    let find = || match view.ask(Request::FindFolder(id)) {
        Ok(Response::FolderFound(folder)) => folder,
        other => panic!("{other:?}"),
    };
    let folder = find();
    assert_eq!(folder, Path::new("2025/cats"));
    let Ok(Response::Browsed(contents)) = view.ask(Request::Browse { library, folder }) else {
        panic!("the folder is not browsed");
    };
    assert_eq!(contents.items, [id]);
    assert_eq!(contents.folders, []);

    let pictures = bench.pictures();
    fs::rename(pictures.join("2025/cats"), pictures.join("2025/dogs")).unwrap();
    view.wait_until("hearing of the move", |view| view.moves > 0);
    let found = view.ask(Request::FindFolder(id));
    let moved = PathBuf::from("2025/dogs");
    assert!(matches!(found, Ok(Response::FolderFound(folder)) if folder == moved));
}

#[test]
fn a_restart_keeps_everything_and_finds_what_it_missed() {
    let mut bench = Bench::start();
    bench.photo("a.jpg", 1);
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(1);
    let request = Request::CreateAlbum {
        name: "Norway".to_owned(),
        items: vec![view.items()[0].id],
    };
    assert!(matches!(view.ask(request), Ok(Response::AlbumCreated(_))));

    bench.kill_and_restart();
    bench.photo("b.jpg", 2);
    let mut view = bench.view();
    view.wait_for_thumbnails(2);

    assert_eq!(view.albums[0].name, "Norway");
    assert_eq!(view.albums[0].items.len(), 1);
}

#[test]
fn lost_thumbnails_are_drawn_again_and_leftovers_removed() {
    let mut bench = Bench::start();
    bench.photo("a.jpg", 1);
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(1);
    let item = view.items()[0].clone();
    let Thumbnail::Ready { version } = item.thumbnail else {
        panic!("no thumbnail for {item:?}");
    };
    let thumbnail = bench.paths.thumbnail(item.id, version);
    let leftover = bench.paths.thumbnail(ItemId(77), 5);
    fs::rename(&thumbnail, &leftover).unwrap();

    bench.kill_and_restart();
    bench.view().wait_for_thumbnails(1);

    wait_until("drawing it again", || thumbnail.exists());
    wait_until("removing the leftover", || !leftover.exists());
}

#[test]
fn a_photo_with_the_wrong_name_is_converted() {
    let bench = Bench::start();
    let named = bench.photo("scan.tiff", 1).with_extension("jpg");
    fs::rename(named.with_extension("tiff"), &named).unwrap();
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(1);

    let Ok(Response::Opened(opened)) = view.ask(Request::Open(view.items()[0].id)) else {
        panic!("the photo did not open");
    };
    assert_ne!(opened.display, named);
    assert!(image::open(opened.display).is_ok());
}

#[test]
fn a_photo_can_be_opened_many_times_at_once() {
    let bench = Bench::start();
    for number in 0..10 {
        bench.photo(&format!("{number}.tiff"), number);
    }
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(10);

    for item in view.items() {
        let answers = thread::scope(|scope| {
            let asking = [(); 6].map(|()| scope.spawn(|| bench.view().ask(Request::Open(item.id))));
            asking.map(|asked| asked.join().unwrap())
        });
        assert!(answers.iter().all(Result::is_ok), "{answers:?}");
    }
}

#[test]
fn a_killed_service_finishes_the_import_after_a_restart() {
    let mut bench = Bench::start();
    for number in 0..120_u8 {
        bench.photo(&format!("{number}.png"), number);
    }
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_until("starting the import", |view| !view.items().is_empty());

    bench.kill_and_restart();

    bench.view().wait_for_thumbnails(120);
}

#[test]
fn a_library_that_disappears_keeps_its_items_and_comes_back() {
    let bench = Bench::start();
    bench.photo("a.jpg", 1);
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(1);
    let id = view.items()[0].id;

    let elsewhere = bench.pictures().with_extension("away");
    fs::rename(bench.pictures(), &elsewhere).unwrap();
    view.wait_for_presence(Presence::Offline);
    assert_eq!(view.items().len(), 1);
    assert_eq!(
        view.ask(Request::Open(id)).unwrap_err(),
        Problem::PhotoOffline
    );

    fs::rename(&elsewhere, bench.pictures()).unwrap();
    view.wait_for_presence(Presence::Online);
    assert!(view.ask(Request::Open(id)).is_ok());
}

#[test]
fn the_last_photo_can_be_deleted() {
    let bench = Bench::start();
    let photo = bench.photo("a.jpg", 1);
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(1);

    fs::remove_file(photo).unwrap();
    view.wait_until("losing the photo", |view| view.items().is_empty());
}

#[test]
fn photos_that_were_away_during_a_restart_come_back() {
    let mut bench = Bench::start();
    let photo = bench.photo("a.jpg", 1);
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(1);
    let id = view.items()[0].id;

    bench.kill();
    let away = bench.beside("a.jpg");
    fs::rename(&photo, &away).unwrap();
    bench.restart();
    let mut view = bench.view();
    view.wait_until("knowing the photo", |view| {
        view.items().len() == 1 && view.libraries[0].presence == Presence::Online
    });
    assert!(view.ask(Request::Open(id)).is_err());

    fs::rename(&away, &photo).unwrap();
    wait_until("opening the photo", || view.ask(Request::Open(id)).is_ok());
}

#[test]
fn blikk_does_not_take_its_own_files_for_photos() {
    let bench = Bench::start();
    let view = bench.view();
    for folder in [bench.paths.cache.clone(), bench.paths.data.join("inner")] {
        fs::create_dir_all(&folder).unwrap();
        let request = Request::AddLibrary {
            name: "Cache".to_owned(),
            folder,
        };
        assert_eq!(view.ask(request).unwrap_err(), Problem::OwnFolder);
    }
}

#[test]
fn a_broken_file_does_not_stop_the_others() {
    let bench = Bench::start();
    fs::write(bench.pictures().join("broken.jpg"), "not a photo").unwrap();
    bench.photo("fine.jpg", 1);
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(2);

    let failed = view
        .items()
        .iter()
        .filter(|item| item.thumbnail == Thumbnail::Failed);
    assert_eq!(failed.count(), 1);
}

#[test]
fn a_folder_cannot_be_added_twice() {
    let bench = Bench::start();
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_until("adding the library", |view| !view.libraries.is_empty());
    fs::create_dir(bench.pictures().join("inner")).unwrap();

    let request = Request::AddLibrary {
        name: "Inner".to_owned(),
        folder: bench.pictures().join("inner"),
    };

    assert_eq!(
        view.ask(request).unwrap_err(),
        Problem::FolderInLibrary {
            library: "Pictures".to_owned()
        }
    );
}

#[test]
fn a_forgotten_library_leaves_its_files_alone() {
    let bench = Bench::start();
    bench.photo("a.jpg", 1);
    let before = bench.contents();
    let mut view = bench.view();
    let library = bench.add_library(&view);
    view.wait_for_thumbnails(1);

    view.ask(Request::ForgetLibrary(library)).unwrap();
    view.wait_until("forgetting the library", |view| {
        view.items().is_empty() && view.libraries.is_empty()
    });

    assert_eq!(bench.contents(), before);
}
