#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the owner of a library"
)]

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _, Write};
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::LeftOut;
use blikk_core::scanned::Scanned;
use proptest::prelude::*;
use tempfile::TempDir;

use crate::confine;
use crate::drive::Drive;
use crate::excerpt::Excerpt;
use crate::process::{Address, Failure, Importer, Opening, Previews, Remote, run};
use crate::shelf::{Placing, Shelf, UNFINISHED};
use crate::source::{Error, Extent, Listing, Moment, Obstacle, Result, Source, SourceFile};

const TAKEN: Duration = Duration::from_secs(1_700_000_000);

pub(crate) fn assemble(source: &mut dyn Source, file: &SourceFile, step: usize) -> Vec<u8> {
    let mut whole = tempfile::tempfile().unwrap();
    for at in (0..file.bytes).step_by(step) {
        let length = (file.bytes - at).min(u64::try_from(step).unwrap());
        let part = source.preview(file, Extent::Part { at, length }).unwrap();
        part.write_to(&whole).unwrap();
    }
    let mut content = Vec::new();
    whole.read_to_end(&mut content).unwrap();
    content
}

#[derive(Default)]
struct Fake {
    files: BTreeMap<PathBuf, Vec<u8>>,
    unplugged_after: Option<usize>,
    unlocked_after: u32,
}

impl Source for Fake {
    fn reach(&mut self) -> Result<Option<Obstacle>> {
        let obstacle = (self.unlocked_after > 0).then_some(Obstacle::Locked);
        self.unlocked_after = self.unlocked_after.saturating_sub(1);
        Ok(obstacle)
    }

    fn preview(&mut self, file: &SourceFile, _: Extent) -> Result<Excerpt> {
        Ok(Excerpt::whole(self.files[&file.path].clone()))
    }

    fn folders(&mut self, _: &Path, _: &mut dyn FnMut(u64) -> Result<()>) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    fn list(&mut self, _: &Scanned, _: &mut dyn FnMut(u64) -> Result<()>) -> Result<Listing> {
        Ok(Listing {
            files: self.files.keys().map(|path| self.file(path)).collect(),
            left_out: LeftOut::default(),
        })
    }

    fn read(
        &mut self,
        file: &SourceFile,
        on_moment: &mut dyn FnMut(Moment<'_>) -> Result<()>,
    ) -> Result<()> {
        for (count, bytes) in self.files[&file.path].chunks(3).enumerate() {
            if self.unplugged_after == Some(count) {
                return Err(Error::Disconnected);
            }
            on_moment(Moment::Bytes(bytes))?;
        }
        Ok(())
    }

    fn fingerprint(&mut self, file: &SourceFile) -> Result<Fingerprint> {
        let content = &self.files[&file.path];
        Fingerprint::of(file.bytes, |offset, length| {
            let start = usize::try_from(offset).unwrap();
            Ok(content[start..][..usize::try_from(length).unwrap()].to_vec())
        })
    }
}

impl Fake {
    fn with(files: &[(&str, &str)]) -> Self {
        let files = files
            .iter()
            .map(|(path, content)| (path.into(), content.as_bytes().to_vec()));
        Self {
            files: files.collect(),
            ..Self::default()
        }
    }

    fn file(&self, path: &Path) -> SourceFile {
        SourceFile {
            path: path.to_owned(),
            bytes: u64::try_from(self.files[path].len()).unwrap(),
            modified: Some(i64::try_from(TAKEN.as_nanos()).unwrap()),
        }
    }
}

pub(crate) struct Library(TempDir);

impl Library {
    pub(crate) fn with(files: &[(&str, &str)]) -> Self {
        let library = Self(tempfile::tempdir().unwrap());
        for (path, content) in files {
            let path = library.0.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        library
    }

    pub(crate) fn contents(&self) -> BTreeMap<String, String> {
        let mut contents = BTreeMap::new();
        let mut folders = vec![self.0.path().to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let name = path.strip_prefix(self.0.path()).unwrap();
                    let content = fs::read_to_string(&path).unwrap();
                    contents.insert(name.display().to_string(), content);
                }
            }
        }
        contents
    }

    fn import(&self, phone: &mut Fake, folder: &str, twins: &[&str]) -> Result<Vec<PathBuf>> {
        let mut importer = Shelf::open(self.0.path(), Duration::ZERO)?;
        let files: Vec<_> = phone.files.keys().cloned().collect();
        let mut placing = Vec::new();
        for path in files.iter().rev() {
            let file = phone.file(path);
            placing.push(Placing {
                fetched: importer.fetch(phone, &file, &mut |_, _| Ok(()))?,
                name: path.file_name().unwrap().to_owned(),
                twins: twins.iter().map(PathBuf::from).collect(),
            });
        }
        importer.place(&placing, Path::new(folder))
    }
}

pub(crate) fn contents(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(path, content)| ((*path).to_owned(), (*content).to_owned()))
        .collect()
}

#[test]
fn a_photo_arrives_in_a_new_folder_with_its_date() {
    let library = Library::with(&[]);
    let mut phone = Fake::with(&[("DCIM/a.jpg", "sea")]);

    let places = library.import(&mut phone, "2024/2024-05-17", &[]).unwrap();

    assert_eq!(places, [Path::new("2024/2024-05-17/a.jpg")]);
    assert_eq!(
        library.contents(),
        contents(&[("2024/2024-05-17/a.jpg", "sea")])
    );
    let added = fs::metadata(library.0.path().join(&places[0])).unwrap();
    assert_eq!(added.modified().unwrap(), SystemTime::UNIX_EPOCH + TAKEN);
}

#[test]
fn another_photo_with_the_same_name_is_never_replaced() {
    let library = Library::with(&[("trip/a.jpg", "old"), ("trip/a (2).jpg", "older")]);
    let mut phone = Fake::with(&[("a.jpg", "new")]);

    let places = library.import(&mut phone, "trip", &[]).unwrap();

    assert_eq!(places, [Path::new("trip/a (3).jpg")]);
    assert_eq!(library.contents()["trip/a.jpg"], "old");
    assert_eq!(library.contents()["trip/a (3).jpg"], "new");
}

#[test]
fn a_photo_that_is_already_there_is_not_added_again() {
    let before = [("trip/a.jpg", "sea"), ("best/Lake.JPG", "lake")];
    let library = Library::with(&before);

    let same_name = library.import(&mut Fake::with(&[("a.jpg", "sea")]), "trip", &[]);
    assert_eq!(same_name.unwrap(), [Path::new("trip/a.jpg")]);

    let mut renamed = Fake::with(&[("b.jpg", "lake")]);
    let twin = library.import(&mut renamed, "trip", &["best/Lake.JPG"]);
    assert_eq!(twin.unwrap(), [Path::new("best/Lake.JPG")]);
    assert_eq!(library.contents(), contents(&before));
}

#[test]
fn a_file_of_the_same_size_is_not_mistaken_for_a_copy() {
    let library = Library::with(&[("best/Lake.JPG", "lake")]);

    let places = library.import(
        &mut Fake::with(&[("b.jpg", "pond")]),
        "trip",
        &["best/Lake.JPG"],
    );

    assert_eq!(places.unwrap(), [Path::new("trip/b.jpg")]);
}

#[test]
fn a_photo_and_its_clip_keep_the_same_name() {
    let library = Library::with(&[("trip/a.heic", "other")]);
    let mut live = Fake::with(&[("a.heic", "photo"), ("a.MOV", "clip")]);

    library.import(&mut live, "trip", &[]).unwrap();

    let expected = [
        ("trip/a.heic", "other"),
        ("trip/a (2).heic", "photo"),
        ("trip/a (2).MOV", "clip"),
    ];
    assert_eq!(library.contents(), contents(&expected));
}

#[test]
fn a_missing_clip_joins_the_photo_that_was_renamed() {
    let library = Library::with(&[("best/Lake.heic", "photo")]);
    let mut live = Fake::with(&[("a.heic", "photo"), ("a.mov", "clip")]);

    library
        .import(&mut live, "trip", &["best/Lake.heic"])
        .unwrap();

    let expected = [("best/Lake.heic", "photo"), ("best/Lake.mov", "clip")];
    assert_eq!(library.contents(), contents(&expected));
}

#[test]
fn a_name_that_windows_forbids_is_changed_for_the_photo_and_its_clip() {
    let library = Library::with(&[]);
    let mut phone = Fake::with(&[("Trip: 12:30?.heic", "sea"), ("Trip: 12:30?.mov", "waves")]);

    let places = library.import(&mut phone, "", &[]).unwrap();

    assert_eq!(places.len(), 2);
    assert_eq!(
        library.contents(),
        contents(&[("Trip_ 12_30_.heic", "sea"), ("Trip_ 12_30_.mov", "waves")])
    );
}

#[test]
fn an_unplugged_phone_leaves_nothing_behind() {
    let library = Library::with(&[]);
    let mut phone = Fake::with(&[("a.jpg", "a long photo")]);
    phone.unplugged_after = Some(2);

    let error = library.import(&mut phone, "trip", &[]).unwrap_err();

    assert!(error.ends_the_import());
    assert!(library.contents().is_empty());
}

#[test]
fn a_file_that_grew_or_shrank_is_refused() {
    for listed in [2, 4] {
        let library = Library::with(&[]);
        let mut phone = Fake::with(&[("a.jpg", "sea")]);
        let mut file = phone.file(Path::new("a.jpg"));
        file.bytes = listed;

        let mut shelf = Shelf::open(library.0.path(), Duration::ZERO).unwrap();
        let fetched = shelf.fetch(&mut phone, &file, &mut |_, _| Ok(()));

        assert!(matches!(fetched, Err(Error::Changed)));
        assert!(library.contents().is_empty());
    }
}

#[test]
fn leftovers_of_a_killed_import_are_removed_and_nothing_else() {
    let notes = format!("{UNFINISHED}/notes.txt");
    let partial = format!("{UNFINISHED}/blikk-part-12.jpg");
    let photo = format!("{UNFINISHED}/123.jpg");
    let library = Library::with(&[(&notes, "mine"), (&photo, "mine"), (&partial, "half")]);

    Shelf::open(library.0.path(), Duration::ZERO).unwrap();

    assert_eq!(
        library.contents(),
        contents(&[(&notes, "mine"), (&photo, "mine")])
    );
}

#[test]
fn names_that_are_too_long_are_shortened() {
    let library = Library::with(&[]);
    let long = format!("{}.jpg", "a".repeat(251));
    let invalid = [[0xff; 100].as_slice(), b".jpg"].concat();
    for content in ["sea", "lake"] {
        for name in [OsStr::new(&long), OsStr::from_bytes(&invalid)] {
            let mut phone = Fake::default();
            phone.files.insert(name.into(), content.into());
            library.import(&mut phone, "trip", &[]).unwrap();
        }
    }

    let contents = library.contents();
    assert_eq!(contents[&format!("trip/{long}")], "sea");
    let second = format!("trip/{} (2).jpg", "a".repeat(247));
    assert_eq!(contents[&second], "lake");
    assert_eq!(contents.len(), 4);
}

#[test]
fn nothing_is_added_through_a_link() {
    for is_outside in [true, false] {
        let elsewhere = Library::with(&[("a.jpg", "sea")]);
        let library = Library::with(&[("real/b.jpg", "lake")]);
        let target = if is_outside {
            elsewhere.0.path().to_owned()
        } else {
            library.0.path().join("real")
        };
        symlink(&target, library.0.path().join("trip")).unwrap();
        for folder in ["trip", "trip/day"] {
            let mut phone = Fake::with(&[("a.jpg", "sea")]);
            let refused = library.import(&mut phone, folder, &[]);
            assert!(matches!(refused, Err(Error::Unwritable(_))), "{refused:?}");
        }
        assert_eq!(fs::read_dir(target).unwrap().count(), 1);
    }
}

#[test]
fn a_foreign_file_in_the_way_of_a_copy_is_left_alone() {
    let library = Library::with(&[("a.jpg", "old")]);
    let unfinished = Shelf::prepare(library.0.path()).unwrap();
    symlink("../a.jpg", unfinished.join("blikk-part-0.jpg")).unwrap();
    let mut phone = Fake::with(&[("b.jpg", "new")]);

    library.import(&mut phone, "trip", &[]).unwrap();

    assert_eq!(library.contents()["a.jpg"], "old");
    assert!(unfinished.join("blikk-part-0.jpg").is_symlink());
}

#[test]
fn only_files_that_were_just_copied_can_be_placed() {
    let notes = format!("{UNFINISHED}/notes.txt");
    let library = Library::with(&[(&notes, "mine")]);
    let mut shelf = Shelf::open(library.0.path(), Duration::ZERO).unwrap();
    let placing = Placing {
        fetched: library.0.path().join(&notes),
        name: "a.jpg".into(),
        twins: Vec::new(),
    };

    let refused = shelf.place(&[placing], Path::new("trip"));
    assert!(matches!(refused, Err(Error::Unwritable(_))), "{refused:?}");
    assert_eq!(library.contents(), contents(&[(&notes, "mine")]));
}

#[test]
fn a_file_that_was_replaced_on_the_card_is_refused() {
    let card = Library::with(&[("a.jpg", "sea")]);
    let library = Library::with(&[]);
    let mut drive = Drive::new(card.0.path().to_owned());
    let listed = drive.list(&Scanned::everything(), &mut |_| Ok(())).unwrap();
    let replaced = File::create(card.0.path().join("a.jpg")).unwrap();
    (&replaced).write_all(b"sky").unwrap();
    replaced
        .set_modified(SystemTime::UNIX_EPOCH + TAKEN)
        .unwrap();

    let mut shelf = Shelf::open(library.0.path(), Duration::ZERO).unwrap();
    let fetched = shelf.fetch(&mut drive, &listed.files[0], &mut |_, _| Ok(()));

    assert!(matches!(fetched, Err(Error::Changed)));
    assert!(library.contents().is_empty());
}

#[test]
fn two_imports_into_one_library_do_not_mix() {
    let library = Library::with(&[]);
    let _first = Shelf::open(library.0.path(), Duration::ZERO).unwrap();

    assert!(matches!(
        Shelf::open(library.0.path(), Duration::ZERO),
        Err(Error::Busy)
    ));
}

#[test]
fn an_import_waits_until_the_last_one_has_ended() {
    let library = Library::with(&[]);
    let ending = Shelf::open(library.0.path(), Duration::ZERO).unwrap();
    let end = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        drop(ending);
    });

    Shelf::open(library.0.path(), Duration::from_secs(10)).unwrap();
    end.join().unwrap();
}

#[test]
fn a_folder_outside_the_library_is_refused() {
    let library = Library::with(&[]);
    for folder in ["..", "a/../../b", "/tmp"] {
        let mut phone = Fake::with(&[("a.jpg", "sea")]);
        let refused = library.import(&mut phone, folder, &[]);
        assert!(matches!(refused, Err(Error::Unwritable(_))), "{refused:?}");
    }
}

#[test]
fn the_kernel_only_lets_an_import_add_files() {
    let library = Library::with(&[("a.jpg", "old"), ("trip/b.jpg", "old")]);
    let root = library.0.path();
    let unfinished = Shelf::prepare(root).unwrap();
    fs::write(unfinished.join("1.jpg"), "new").unwrap();
    fs::write(unfinished.join("2.jpg"), "new").unwrap();

    thread::scope(|scope| {
        scope.spawn(|| {
            confine::to_adding(root, &[&unfinished]).unwrap();

            for denied in [
                fs::write(root.join("a.jpg"), "changed"),
                fs::remove_file(root.join("a.jpg")),
                fs::rename(root.join("a.jpg"), root.join("trip/a.jpg")),
                fs::rename(root.join("a.jpg"), root.join("c.jpg")),
                fs::rename(unfinished.join("1.jpg"), root.join("a.jpg")),
                fs::remove_dir_all(root.join("trip")),
            ] {
                assert_eq!(denied.unwrap_err().kind(), ErrorKind::PermissionDenied);
            }
            fs::create_dir(root.join("new")).unwrap();
            fs::rename(unfinished.join("1.jpg"), root.join("new/1.jpg")).unwrap();
            fs::remove_file(unfinished.join("2.jpg")).unwrap();
        });
    });
    let expected = [
        ("a.jpg", "old"),
        ("trip/b.jpg", "old"),
        ("new/1.jpg", "new"),
    ];
    assert_eq!(library.contents(), contents(&expected));
}

pub(crate) struct NoPreviews;

impl Previews for NoPreviews {
    fn next(&mut self) -> Option<(SourceFile, Extent)> {
        None
    }

    fn show(&mut self, _: std::result::Result<Excerpt, Failure>) {}
}

pub(crate) struct Desk {
    remote: Option<Remote<UnixStream, UnixStream>>,
    importer: JoinHandle<io::Result<()>>,
}

impl Desk {
    fn open(card: &Library, library: &Library) -> Self {
        Self::at(Address::Drive(card.0.path().to_owned()), library)
    }

    pub(crate) fn at(address: Address, library: &Library) -> Self {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let input = theirs.try_clone().unwrap();
        let importer = thread::spawn(move || run(input, theirs));
        let opening = Opening {
            address,
            library: library.0.path().to_owned(),
        };
        let orders = ours.try_clone().unwrap();
        Self {
            remote: Some(Remote::open(ours, orders, &opening).unwrap()),
            importer,
        }
    }

    pub(crate) fn remote(&mut self) -> &mut Remote<UnixStream, UnixStream> {
        self.remote.as_mut().unwrap()
    }

    pub(crate) fn close(mut self) {
        drop(self.remote.take());
        self.importer.join().unwrap().unwrap();
    }
}

#[test]
fn a_drive_is_never_imported_into_a_library_on_it() {
    let drive = Library::with(&[("DCIM/a.jpg", "sea"), ("Pictures/b.jpg", "sky")]);
    let root = drive.0.path();
    for (source, library) in [("", ""), ("", "Pictures"), ("DCIM", "")] {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let input = theirs.try_clone().unwrap();
        let importer = thread::spawn(move || run(input, theirs));
        let opening = Opening {
            address: Address::Drive(root.join(source)),
            library: root.join(library),
        };
        let refused = Remote::open(ours.try_clone().unwrap(), ours, &opening);
        assert_eq!(refused.err(), Some(Failure::from(&Error::Overlapping)));
        importer.join().unwrap().unwrap();
        assert!(!root.join(library).join(UNFINISHED).exists());
    }
}

#[test]
fn a_card_is_imported_by_a_confined_process() {
    let card = Library::with(&[
        ("DCIM/100/a.jpg", "sea"),
        ("PRIVATE/CLIP/b.MP4", "film"),
        ("DCIM/100/c.xyz", "raw"),
        ("d.XYZ", "raw"),
        (".Trash/e.jpg", "old"),
        ("$RECYCLE.BIN/f.jpg", "old"),
    ]);
    let library = Library::with(&[]);
    let mut desk = Desk::open(&card, &library);
    let on_progress = &mut |_| ControlFlow::Continue(());

    let mut listing = desk
        .remote()
        .list(Scanned::everything(), on_progress)
        .unwrap();
    listing
        .files
        .sort_by(|one, other| one.path.cmp(&other.path));
    let paths = listing.files.iter().map(|file| file.path.as_path());
    assert!(paths.eq(["DCIM/100/a.jpg", "PRIVATE/CLIP/b.MP4"].map(Path::new)));
    let left_out = LeftOut {
        kinds: [("XYZ".to_owned(), 2)].into(),
        ..LeftOut::default()
    };
    assert_eq!(listing.left_out, left_out);
    listing.files.truncate(1);
    let fetched = desk
        .remote()
        .fetch(listing.files, on_progress, &mut NoPreviews)
        .unwrap();
    let placing = Placing {
        fetched: fetched[0].clone(),
        name: "a.jpg".into(),
        twins: Vec::new(),
    };
    let places = desk.remote().place(vec![placing], "trip".into()).unwrap();
    assert_eq!(places, [Path::new("trip/a.jpg")]);

    desk.close();
    assert_eq!(library.contents(), contents(&[("trip/a.jpg", "sea")]));
}

#[test]
fn a_folder_that_cannot_be_read_is_named() {
    let card = Library::with(&[("a.jpg", "sea")]);
    let hidden = card.0.path().join("lost+found");
    fs::create_dir(&hidden).unwrap();
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o000)).unwrap();

    let mut drive = Drive::new(card.0.path().to_owned());
    let listing = drive.list(&Scanned::everything(), &mut |_| Ok(())).unwrap();
    assert_eq!(listing.files.len(), 1);
    assert_eq!(listing.left_out.unreadable, [Path::new("lost+found")]);
}

#[test]
fn only_the_chosen_folders_of_a_card_are_listed() {
    let card = Library::with(&[
        ("DCIM/a.jpg", "sea"),
        ("DCIM/old/b.jpg", "sky"),
        ("DCIM/old/best/c.jpg", "sun"),
        ("Scans/d.jpg", "map"),
        ("Scans/e.pdf", "text"),
        (".hidden/f.jpg", "dark"),
        ("g.jpg", "loose"),
    ]);
    let mut drive = Drive::new(card.0.path().to_owned());
    let mut folders = |parent: &str| {
        let mut folders = drive.folders(Path::new(parent), &mut |_| Ok(())).unwrap();
        folders.sort();
        folders
    };
    assert_eq!(folders(""), ["DCIM", "Scans"].map(PathBuf::from));
    assert_eq!(folders("DCIM"), [Path::new("DCIM/old")]);
    assert_eq!(folders("DCIM/old/best"), Vec::<PathBuf>::new());

    let mut scanned = Scanned::default();
    scanned.set(Path::new("DCIM"), true);
    scanned.set(Path::new("DCIM/old"), false);
    scanned.set(Path::new("DCIM/old/best"), true);
    let listing = drive.list(&scanned, &mut |_| Ok(())).unwrap();
    let mut paths: Vec<_> = listing.files.into_iter().map(|file| file.path).collect();
    paths.sort();
    assert_eq!(
        paths,
        ["DCIM/a.jpg", "DCIM/old/best/c.jpg"].map(PathBuf::from)
    );
    assert_eq!(listing.left_out, LeftOut::default());
}

#[test]
fn a_cancelled_copy_leaves_nothing_and_the_next_one_works() {
    let card = Library::with(&[("a.jpg", "sea")]);
    let video = File::create(card.0.path().join("b.mp4")).unwrap();
    video.set_len(3_000_000_000).unwrap();
    let library = Library::with(&[]);
    let mut desk = Desk::open(&card, &library);
    let files = desk
        .remote()
        .list(Scanned::everything(), &mut |_| ControlFlow::Continue(()))
        .unwrap()
        .files;
    let (photo, video) = (files[0].clone(), files[1].clone());

    let cancelled = desk.remote().fetch(
        vec![photo.clone(), video],
        &mut |_| ControlFlow::Break(()),
        &mut NoPreviews,
    );
    assert_eq!(cancelled.unwrap_err(), Failure::Cancelled);
    assert!(library.contents().is_empty());

    let fetched = desk.remote().fetch(
        vec![photo],
        &mut |_| ControlFlow::Continue(()),
        &mut NoPreviews,
    );
    assert_eq!(fetched.unwrap().len(), 1);
    desk.close();
    assert!(library.contents().is_empty());
}

fn files() -> impl Strategy<Value = Vec<(String, String)>> {
    let name = "(x/|y/)?[ab](\\.jpg|\\.mov)";
    prop::collection::vec((name, "[pq]{1,2}"), 0..6)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn imports_add_everything_and_change_nothing(there in files(), photos in files()) {
        let refs: Vec<_> = there.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let library = Library::with(&refs);
        let before = library.contents();
        let twins: Vec<_> = before.keys().map(String::as_str).collect();

        for (path, content) in &photos {
            let mut phone = Fake::with(&[(path, content)]);
            let places = library.import(&mut phone, "x", &twins).unwrap();
            let place = places[0].display().to_string();
            prop_assert_eq!(&library.contents()[&place], content);
        }

        let after = library.contents();
        for (path, content) in &before {
            prop_assert_eq!(after.get(path), Some(content));
        }
        prop_assert!(after.len() <= before.len() + photos.len());
    }
}

#[test]
fn a_locked_phone_is_waited_for() {
    let library = Library::with(&[]);
    let shelf = Shelf::open(library.0.path(), Duration::ZERO).unwrap();
    let (ours, theirs) = UnixStream::pair().unwrap();
    let output = theirs.try_clone().unwrap();
    let process = thread::spawn(move || {
        let phone = Fake {
            unlocked_after: 2,
            ..Fake::default()
        };
        let source = Box::new(phone);
        Importer { source, shelf }.serve(theirs, output)
    });
    let mut remote = Remote::new(ours.try_clone().unwrap(), ours);
    let mut obstacles = Vec::new();

    let reached = remote.reach(&mut |obstacle| {
        obstacles.push(obstacle);
        ControlFlow::Continue(())
    });

    assert_eq!(reached, Ok(()));
    assert_eq!(obstacles, [Obstacle::Locked; 2]);
    drop(remote);
    process.join().unwrap().unwrap();
}
