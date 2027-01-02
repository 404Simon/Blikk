#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the user of a library"
)]

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::slice;

use crate::imports::{Copied, Import, Original};
use crate::reconcile::{Plan, reconcile};
use crate::scan::scan;
use crate::scope::Scopes;
use crate::store::{Job, Store};
use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::{AlbumChoice, Device};
use blikk_core::item::{
    Inspection, Item, ItemId, Kind, LibraryId, LocalTime, Place, Progress, Size, Thumbnail,
};
use blikk_core::scanned::Scanned;
use blikk_core::timeline::Timeline;
use proptest::prelude::*;
use tempfile::TempDir;

struct Bench {
    folder: TempDir,
    store: Store,
    library: LibraryId,
    timeline: Timeline,
}

impl Bench {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("pictures")).unwrap();
        let mut store = Store::open(&folder.path().join("index.db")).unwrap();
        let place = Place::Folder(folder.path().join("pictures"));
        let library = store.add_library("Pictures", &place).unwrap();
        Self {
            folder,
            store,
            library,
            timeline: Timeline::default(),
        }
    }

    fn pictures(&self) -> PathBuf {
        self.folder.path().join("pictures")
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.pictures().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn scan(&mut self) {
        self.scan_only(&Scopes::everything());
    }

    fn scan_only(&mut self, scopes: &Scopes) {
        let found = scan(&self.pictures(), scopes).unwrap().found;
        let plan = reconcile(self.store.known(self.library, scopes).unwrap(), found);
        let change = self.store.apply(self.library, &plan).unwrap();
        self.timeline.apply(change);
    }

    fn inspect(&mut self, limit: u32) {
        let jobs = self.store.to_inspect(self.library, limit).unwrap();
        let results: Vec<_> = jobs
            .into_iter()
            .map(|job| {
                let is_clip = job.path.extension().is_some_and(|name| name == "mov");
                let inspection = Inspection {
                    taken: LocalTime(job.stamp.bytes.cast_signed()),
                    size: Some(Size {
                        width: 40,
                        height: 30,
                    }),
                    milliseconds: is_clip.then_some(3_000),
                    motion: None,
                    fingerprint: Some(Fingerprint(job.stamp.bytes.cast_signed())),
                };
                (job, inspection)
            })
            .collect();
        self.timeline.apply(self.store.inspected(&results).unwrap());
    }

    fn update(&mut self) {
        self.scan();
        self.inspect(u32::MAX);
    }

    fn reopen(&mut self) {
        self.store = Store::open(&self.folder.path().join("index.db")).unwrap();
        self.timeline = Timeline::new(self.store.items().unwrap());
    }

    fn items(&self) -> &[Item] {
        self.timeline.items()
    }

    fn only(&self) -> &Item {
        assert_eq!(self.items().len(), 1);
        &self.items()[0]
    }

    fn files(&self) -> BTreeSet<PathBuf> {
        let known = self
            .store
            .known(self.library, &Scopes::everything())
            .unwrap();
        known.into_iter().map(|known| known.path).collect()
    }
}

#[test]
fn a_raw_and_a_photo_with_the_same_name_are_one_item() {
    let mut bench = Bench::new();
    bench.write("P1.RW2", "raw");
    bench.update();
    let raw = bench.only().id;

    bench.write("P1.JPG", "photo");
    bench.update();
    let photo = bench.only().id;
    assert_ne!(photo, raw);

    fs::remove_file(bench.pictures().join("P1.JPG")).unwrap();
    bench.update();
    assert_eq!(bench.only().id, raw);
}

#[test]
fn a_short_clip_beside_a_photo_makes_it_live() {
    let mut bench = Bench::new();
    bench.write("IMG_1.HEIC", "photo");
    bench.write("IMG_1.mov", "clip");
    bench.update();

    let item = bench.only();
    assert_eq!(item.kind, Kind::Live);
    let files = bench.store.files(item.id).unwrap().unwrap();
    assert_eq!(files.path, Path::new("IMG_1.HEIC"));
    assert_eq!(files.clip.unwrap(), Path::new("IMG_1.mov"));
}

#[test]
fn an_album_keeps_a_photo_that_was_moved() {
    let mut bench = Bench::new();
    bench.write("a.jpg", "photo");
    bench.update();
    let id = bench.only().id;
    bench.store.create_album("Norway", &[id]).unwrap();

    fs::create_dir(bench.pictures().join("trip")).unwrap();
    fs::rename(
        bench.pictures().join("a.jpg"),
        bench.pictures().join("trip/b.jpg"),
    )
    .unwrap();
    bench.update();

    assert_eq!(bench.store.albums().unwrap()[0].items, [id]);
    assert_eq!(
        bench.store.files(id).unwrap().unwrap().path,
        Path::new("trip/b.jpg")
    );
}

#[test]
fn a_photo_that_is_gone_does_not_keep_the_others_out_of_an_album() {
    let mut bench = Bench::new();
    bench.write("a.jpg", "sea");
    bench.update();
    let id = bench.only().id;
    let gone = ItemId(id.0 + 1);

    let album = bench.store.create_album("Norway", &[gone]).unwrap();
    bench.store.add_to_album(album, &[gone, id]).unwrap();
    assert_eq!(bench.store.albums().unwrap()[0].items, [id]);
}

#[test]
fn files_that_swap_names_keep_their_identities() {
    let mut bench = Bench::new();
    bench.write("a.jpg", "first");
    bench.write("b.jpg", "second one");
    bench.update();
    let path_of = |bench: &Bench, id| bench.store.files(id).unwrap().unwrap().path;
    let [first, second] = ["a.jpg", "b.jpg"].map(|name| {
        let mut ids = bench.items().iter().map(|item| item.id);
        ids.find(|id| path_of(&bench, *id) == Path::new(name))
            .unwrap()
    });

    let pictures = bench.pictures();
    fs::rename(pictures.join("a.jpg"), pictures.join("c.jpg")).unwrap();
    fs::rename(pictures.join("b.jpg"), pictures.join("a.jpg")).unwrap();
    fs::rename(pictures.join("c.jpg"), pictures.join("b.jpg")).unwrap();
    bench.update();

    assert_eq!(bench.items().len(), 2);
    assert_eq!(path_of(&bench, first), Path::new("b.jpg"));
    assert_eq!(path_of(&bench, second), Path::new("a.jpg"));
}

#[test]
fn files_in_folders_that_differ_in_case_stay_apart() {
    let mut bench = Bench::new();
    bench.write("Trip/IMG_1.JPG", "photo");
    bench.write("trip/IMG_1.RW2", "raw");
    bench.write("Trip/img_2.jpg", "photo");
    bench.write("Trip/IMG_2.RW2", "raw");
    bench.update();

    assert_eq!(bench.items().len(), 3);
}

#[test]
fn a_forgotten_library_takes_its_items_along() {
    let mut bench = Bench::new();
    bench.write("a.jpg", "photo");
    bench.update();

    let change = bench.store.forget_library(bench.library).unwrap();
    bench.timeline.apply(change);

    assert_eq!(bench.items(), []);
    assert_eq!(bench.store.items().unwrap(), []);
}

#[test]
fn an_unreadable_folder_is_reported() {
    use std::os::unix::fs::PermissionsExt;
    let bench = Bench::new();
    bench.write("locked/a.jpg", "photo");
    let locked = bench.pictures().join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let scan = scan(&bench.pictures(), &Scopes::everything()).unwrap();

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(scan.found, []);
    assert_eq!(scan.unreadable, [PathBuf::from("locked")]);
}

fn card(library: LibraryId) -> Import {
    Import {
        library,
        device: Device::Drive {
            volume: "card".to_owned(),
        },
    }
}

fn leads(paths: &[&str]) -> Vec<PathBuf> {
    paths.iter().map(PathBuf::from).collect()
}

#[test]
fn a_finished_import_is_the_same_before_and_after_a_scan() {
    for is_scanned_first in [true, false] {
        let mut bench = Bench::new();
        let import = card(bench.library);
        let album = AlbumChoice::New("Norway".to_owned());
        bench
            .store
            .enqueue(&import, &leads(&["IMG_1.HEIC"]), None, Some(&album))
            .unwrap();
        let queued = bench.store.next_in_queue(&import).unwrap().unwrap();
        bench.write("day/IMG_1.HEIC", "photo");
        bench.write("day/IMG_1.mov", "clip");
        let found = scan(&bench.pictures(), &Scopes::everything())
            .unwrap()
            .found;
        let original = Original {
            path: "IMG_1.HEIC".into(),
            bytes: 5,
            modified: None,
        };
        let copy = Copied {
            original: original.clone(),
            file: "day/IMG_1.HEIC".into(),
            fingerprint: Fingerprint(7),
        };

        if is_scanned_first {
            bench.update();
        }
        let change = bench
            .store
            .finish_import(&import, &queued, slice::from_ref(&copy), &found)
            .unwrap();
        bench.timeline.apply(change);
        let candidates = bench.store.candidates(bench.library).unwrap();
        let mut candidates = candidates.values().flatten();
        assert!(candidates.any(|candidate| {
            candidate.file.path == copy.file && candidate.fingerprint.is_some()
        }));
        bench.update();

        let item = bench.only();
        assert_eq!(item.kind, Kind::Live);
        assert_eq!(bench.store.albums().unwrap()[0].items, [item.id]);
        let imported = bench.store.imported(&import).unwrap();
        assert_eq!(imported[0].original, original);
        assert_eq!(imported[0].file.path, copy.file);
        assert_eq!(bench.store.next_in_queue(&import).unwrap(), None);
        assert_eq!(bench.files().len(), 2);

        fs::rename(
            bench.pictures().join("day/IMG_1.HEIC"),
            bench.pictures().join("lake.HEIC"),
        )
        .unwrap();
        bench.update();
        let imported = bench.store.imported(&import).unwrap();
        assert_eq!(imported[0].file.path, Path::new("lake.HEIC"));
        fs::remove_file(bench.pictures().join("lake.HEIC")).unwrap();
        bench.update();
        assert_eq!(bench.store.imported(&import).unwrap(), []);
    }
}

#[test]
fn a_queue_survives_a_restart_and_belongs_to_one_device() {
    let mut bench = Bench::new();
    let import = card(bench.library);
    let other = Import {
        device: Device::Drive {
            volume: "other".to_owned(),
        },
        ..import.clone()
    };
    let folder = Some(Path::new("Trips"));
    let queue = leads(&["b.jpg", "a.jpg", "c.jpg"]);
    bench.store.enqueue(&import, &queue, folder, None).unwrap();
    bench.reopen();

    let waiting = bench.store.queue(&import).unwrap();
    let paths: Vec<_> = waiting.iter().map(|queued| &queued.path).collect();
    assert_eq!(paths, queue.iter().collect::<Vec<_>>());
    assert_eq!(bench.store.queue(&other).unwrap(), []);
    bench.store.dequeue(&waiting[0]).unwrap();
    let next = bench.store.next_in_queue(&import).unwrap().unwrap();
    assert_eq!(next.path, Path::new("a.jpg"));
    assert_eq!(next.folder.as_deref(), folder);
    bench.store.clear_queue(&other).unwrap();
    assert_eq!(bench.store.queue(&import).unwrap().len(), 2);
    bench.store.forget_library(bench.library).unwrap();
    assert_eq!(bench.store.queue(&import).unwrap(), []);
}

#[test]
fn finishing_a_photo_keeps_a_newer_request_for_it() {
    let mut bench = Bench::new();
    let import = card(bench.library);
    let photo = leads(&["a.jpg"]);
    bench.store.enqueue(&import, &photo, None, None).unwrap();
    let stopped = bench.store.next_in_queue(&import).unwrap().unwrap();
    bench.store.clear_queue(&import).unwrap();
    let folder = Path::new("Norway");
    bench
        .store
        .enqueue(&import, &photo, Some(folder), None)
        .unwrap();

    bench
        .store
        .finish_import(&import, &stopped, &[], &[])
        .unwrap();

    let next = bench.store.next_in_queue(&import).unwrap().unwrap();
    assert_eq!(next.folder.as_deref(), Some(folder));
}

#[test]
fn a_deleted_album_does_not_stop_the_photos_that_wait_for_it() {
    let mut bench = Bench::new();
    let import = card(bench.library);
    let album = bench.store.create_album("Norway", &[]).unwrap();
    let choice = AlbumChoice::Existing(album);
    bench
        .store
        .enqueue(&import, &leads(&["a.jpg"]), None, Some(&choice))
        .unwrap();

    bench.store.delete_album(album).unwrap();

    let next = bench.store.next_in_queue(&import).unwrap().unwrap();
    assert_eq!(next.album, None);
}

#[derive(Clone, Debug)]
enum Step {
    Write(String, String),
    Move(String, String),
    Remove(String),
    Scan,
    Inspect(u32),
    Restart,
}

fn path() -> impl Strategy<Value = String> {
    "(x/|y/)?[ab]\\.(jpg|png|rw2|mov)"
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (path(), "[a-z]{1,9}").prop_map(|(path, content)| Step::Write(path, content)),
        3 => (path(), path()).prop_map(|(from, to)| Step::Move(from, to)),
        2 => path().prop_map(Step::Remove),
        3 => Just(Step::Scan),
        2 => (1..4_u32).prop_map(Step::Inspect),
        1 => Just(Step::Restart),
    ]
}

fn without_ids(items: &[Item]) -> Vec<Item> {
    let mut items: Vec<_> = items
        .iter()
        .map(|item| Item {
            id: ItemId(0),
            ..item.clone()
        })
        .collect();
    items.sort_by_key(|item| format!("{item:?}"));
    items
}

proptest! {
    #[test]
    fn scanning_only_what_changed_is_as_good_as_scanning_everything(
        steps in prop::collection::vec(step(), 1..40)
    ) {
        let mut bench = Bench::new();
        let mut touched = Scopes::default();
        for step in steps {
            let pictures = bench.pictures();
            match step {
                Step::Write(path, content) => {
                    bench.write(&path, &content);
                    touched.add(path.into());
                }
                Step::Move(from, to) => {
                    fs::create_dir_all(pictures.join(&to).parent().unwrap()).unwrap();
                    drop(fs::rename(pictures.join(&from), pictures.join(&to)));
                    touched.add(from.into());
                    touched.add(to.into());
                }
                Step::Remove(path) => {
                    drop(fs::remove_file(pictures.join(&path)));
                    touched.add(path.into());
                }
                Step::Scan => bench.scan_only(&std::mem::take(&mut touched)),
                Step::Inspect(limit) => bench.inspect(limit),
                Step::Restart => bench.reopen(),
            }
        }
        bench.scan_only(&touched);
        let everything = Scopes::everything();
        let found = scan(&bench.pictures(), &everything).unwrap().found;
        let known = bench.store.known(bench.library, &everything).unwrap();
        prop_assert_eq!(reconcile(known, found), Plan::default());
    }

    #[test]
    fn the_index_always_ends_up_like_a_fresh_scan(steps in prop::collection::vec(step(), 1..40)) {
        let mut bench = Bench::new();
        for step in steps {
            let pictures = bench.pictures();
            match step {
                Step::Write(path, content) => bench.write(&path, &content),
                Step::Move(from, to) => {
                    let to = pictures.join(to);
                    fs::create_dir_all(to.parent().unwrap()).unwrap();
                    drop(fs::rename(pictures.join(from), to));
                }
                Step::Remove(path) => drop(fs::remove_file(pictures.join(path))),
                Step::Scan => bench.scan(),
                Step::Inspect(limit) => bench.inspect(limit),
                Step::Restart => bench.reopen(),
            }
        }
        bench.update();
        let stored = Timeline::new(bench.store.items().unwrap());
        prop_assert_eq!(bench.items(), stored.items());

        let updated = (bench.files(), without_ids(bench.items()));
        let fresh_library = bench.store.forget_library(bench.library).unwrap();
        bench.timeline.apply(fresh_library);
        bench.library = bench.store.add_library("Fresh", &Place::Folder(bench.pictures())).unwrap();
        bench.update();
        let library = LibraryId(1);
        let fresh: Vec<_> = bench.items().iter().map(|item| Item { library, ..item.clone() }).collect();
        prop_assert_eq!(updated, (bench.files(), without_ids(&fresh)));
    }
}

#[test]
fn every_device_keeps_its_own_folders() {
    let mut bench = Bench::new();
    let [one, two] = ["one", "two"].map(|id| Device::Android { id: id.to_owned() });
    assert_eq!(bench.store.scanned(&one).unwrap(), None);

    let mut chosen = Scanned::usual(&one);
    chosen.set(Path::new("Pictures/Screenshots"), true);
    bench.store.set_scanned(&one, &chosen).unwrap();
    bench
        .store
        .set_scanned(&two, &Scanned::everything())
        .unwrap();
    assert_eq!(bench.store.scanned(&one).unwrap(), Some(chosen.clone()));

    chosen.set(Path::new("DCIM"), false);
    bench.store.set_scanned(&one, &chosen).unwrap();
    assert_eq!(bench.store.scanned(&one).unwrap(), Some(chosen));
    assert_eq!(
        bench.store.scanned(&two).unwrap(),
        Some(Scanned::everything())
    );
}

#[test]
fn a_video_is_read_again_once_its_codec_is_there() {
    let mut bench = Bench::new();
    bench.write("a.mov", "film");
    bench.scan();
    let unread = |job: &Job| Inspection {
        taken: LocalTime(job.stamp.modified),
        size: None,
        milliseconds: None,
        motion: None,
        fingerprint: None,
    };
    let draw = |bench: &mut Bench, thumbnail| {
        let job = bench.store.to_draw(bench.library, 1).unwrap().remove(0);
        let change = bench.store.drawn(&[(job, thumbnail)]).unwrap();
        bench.timeline.apply(change);
    };
    let job = bench.store.to_inspect(bench.library, 1).unwrap().remove(0);
    let change = bench
        .store
        .inspected(&[(job.clone(), unread(&job))])
        .unwrap();
    bench.timeline.apply(change);
    draw(&mut bench, Thumbnail::MissingCodec);
    assert_eq!(bench.only().thumbnail, Thumbnail::MissingCodec);
    assert_eq!(bench.store.unfinished(bench.library).unwrap().files, 0);

    bench.store.retry_missing_codecs().unwrap();
    bench.reopen();
    assert_eq!(bench.only().thumbnail, Thumbnail::Pending);
    draw(&mut bench, Thumbnail::Ready { version: 7 });
    bench.inspect(1);

    assert_eq!(bench.only().kind, Kind::Video { milliseconds: 3000 });
    assert_eq!(bench.only().thumbnail, Thumbnail::Ready { version: 7 });
    assert_eq!(bench.store.unfinished(bench.library).unwrap().files, 0);
}

#[test]
fn a_file_counts_once_although_it_is_read_and_drawn() {
    let mut bench = Bench::new();
    for name in ["a.jpg", "b.jpg", "c.jpg", "d.jpg"] {
        bench.write(name, name);
    }
    bench.scan();
    let all = bench.store.unfinished(bench.library).unwrap();
    let progress = |bench: &Bench| all.progress(bench.store.unfinished(bench.library).unwrap());
    let done = |done| Progress { done, total: 4 };

    assert_eq!(all.files, 4);
    assert_eq!(progress(&bench), done(0));
    bench.inspect(4);
    assert_eq!(progress(&bench), done(2));
    let jobs = bench.store.to_draw(bench.library, 4).unwrap();
    let drawn: Vec<_> = jobs
        .into_iter()
        .map(|job| (job, Thumbnail::Ready { version: 1 }))
        .collect();
    bench.store.drawn(&drawn).unwrap();
    assert_eq!(progress(&bench), done(4));
}

#[test]
fn files_that_arrive_while_others_are_read_do_not_turn_the_progress_back() {
    let mut bench = Bench::new();
    for name in ["a.jpg", "b.jpg", "c.jpg", "d.jpg"] {
        bench.write(name, name);
    }
    bench.scan();
    let all = bench.store.unfinished(bench.library).unwrap();
    bench.inspect(4);
    let read = bench.store.unfinished(bench.library).unwrap();
    assert_eq!(all.progress(read), Progress { done: 2, total: 4 });

    bench.write("e.jpg", "later");
    bench.scan();
    let left = bench.store.unfinished(bench.library).unwrap();
    let progress = all.with_new(read, left).progress(left);
    assert_eq!(progress, Progress { done: 2, total: 5 });
}

fn folders(bench: &Bench, folder: &str) -> Vec<(String, u64)> {
    let contents = bench.store.browse(bench.library, Path::new(folder));
    let folders = contents.unwrap().folders.into_iter();
    folders
        .map(|folder| (folder.name.to_string_lossy().into_owned(), folder.items))
        .collect()
}

#[test]
fn a_folder_shows_what_is_directly_in_it() {
    let mut bench = Bench::new();
    for path in [
        "top.jpg",
        "b/one.jpg",
        "b/deep/er/two.jpg",
        "b-c/three.jpg",
        "b.d/four.jpg",
        "A/five.jpg",
    ] {
        bench.write(path, path);
    }
    bench.write("notes/list.txt", "no photo");
    bench.update();

    let counted = |name: &str, items| (name.to_owned(), items);
    assert_eq!(
        folders(&bench, ""),
        [
            counted("A", 1),
            counted("b", 2),
            counted("b-c", 1),
            counted("b.d", 1)
        ]
    );
    assert_eq!(folders(&bench, "b"), [counted("deep", 1)]);
    assert_eq!(folders(&bench, "b/deep/er"), []);

    for (folder, file) in [("", "top.jpg"), ("b", "one.jpg"), ("b/deep/er", "two.jpg")] {
        let folder = Path::new(folder);
        let items = bench.store.browse(bench.library, folder).unwrap().items;
        let [item] = items[..] else {
            panic!("{items:?} in {folder:?}");
        };
        let shown = bench.store.files(item).unwrap().unwrap();
        assert_eq!(shown.path, folder.join(file));
    }
    let nowhere = bench.store.browse(bench.library, Path::new("b/gone"));
    assert!(nowhere.unwrap().is_empty());
}

#[test]
fn a_folder_counts_items_and_shows_the_newest() {
    let mut bench = Bench::new();
    bench.write("trip/P1.RW2", "raw");
    bench.write("trip/P1.JPG", "the newest, as the bench dates by length");
    bench.write("trip/IMG_1.HEIC", "photo");
    bench.write("trip/IMG_1.mov", "clip");
    bench.update();
    let newest = bench.items()[0].id;

    let contents = bench.store.browse(bench.library, Path::new("")).unwrap();
    let [trip] = &contents.folders[..] else {
        panic!("{contents:?}");
    };
    assert_eq!((trip.items, trip.cover), (2, newest));
}

#[test]
fn names_that_are_not_text_are_browsed_and_stay_known() {
    let mut bench = Bench::new();
    let name = Path::new(OsStr::from_bytes(b"\xff\xffr"));
    fs::create_dir(bench.pictures().join(name)).unwrap();
    fs::write(bench.pictures().join(name).join("a.jpg"), "a").unwrap();
    bench.update();
    bench.update();

    let id = bench.only().id;
    let root = bench.store.browse(bench.library, Path::new("")).unwrap();
    assert_eq!(root.folders[0].name, name);
    let inside = bench.store.browse(bench.library, name).unwrap();
    assert_eq!(inside.items, [id]);
}
