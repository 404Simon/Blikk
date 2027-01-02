#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the user of a card and a library"
)]

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime};

use blikk_core::client::Answer;
use blikk_core::import::{AlbumChoice, Device, Folder, ShotState, Stage};
use blikk_core::item::{Album, LibraryId, Thumbnail};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Copy, Request, Response};

use crate::bench::{Bench, View, photo, wait_until};
use crate::computer::Computer;

const TAKEN: Duration = Duration::from_hours(472_236);
const DAY: &str = "2023/2023-11-15";

struct Desk {
    bench: Bench,
    computer: Computer,
    view: View,
    library: LibraryId,
}

impl Desk {
    fn with_card(files: u8) -> Self {
        Self::with(files, Bench::launch)
    }

    fn with(files: u8, launch: impl FnOnce(Bench) -> Bench) -> Self {
        let bench = Bench::prepare();
        let computer = Computer::start(&bench);
        let bench = launch(bench);
        let card = bench.beside("card");
        for shade in 0..files {
            shoot(&card.join(format!("DCIM/IMG_{shade}.jpg")), shade);
        }
        fs::create_dir_all(&card).unwrap();
        computer.plug("card", "CANON", false, &card);
        let mut view = bench.view();
        let library = bench.add_library(&view);
        view.wait_until("seeing the card", |view| {
            !view.sources.is_empty()
                && view
                    .libraries
                    .iter()
                    .all(|library| library.progress.is_none())
        });
        Self {
            bench,
            computer,
            view,
            library,
        }
    }

    fn card(&self) -> PathBuf {
        self.bench.beside("card")
    }

    fn open(&mut self) {
        self.open_from("card");
    }

    fn open_from(&mut self, volume: &str) {
        self.view.ask(open(self.library, volume)).unwrap();
        self.view.wait_until("listing the card", |view| {
            view.import.as_ref().is_some_and(|import| {
                import.source.device == card(volume) && import.stage == Stage::Ready
            })
        });
    }

    fn reopen(&mut self) {
        self.view.ask(Request::LeaveImport).unwrap();
        self.view.wait_until("closing the import", |view| {
            stage(view).is_none_or(|stage| *stage == Stage::Closed)
        });
        self.open();
    }

    fn copy(&self, folder: Option<&str>, album: Option<AlbumChoice>) -> Answer {
        let copy = Copy {
            shots: self.view.shots.iter().map(|shot| shot.id).collect(),
            folder: folder.map(|folder| Folder::try_from(PathBuf::from(folder)).unwrap()),
            album,
        };
        self.view.ask(Request::Copy(copy))
    }

    fn wait_for_copies(&mut self, copied: u64) {
        self.view.wait_until("copying", |view| {
            view.import
                .as_ref()
                .is_some_and(|import| import.copied == copied && import.copying.is_none())
        });
    }

    fn on_card(&self) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
        let mut files: Vec<_> = fs::read_dir(self.card().join("DCIM"))
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                (path.clone(), fs::read(&path).unwrap(), modified)
            })
            .collect();
        files.sort();
        files
    }

    fn added(&self) -> BTreeSet<String> {
        let root = self.bench.pictures();
        let contents = self.bench.contents().into_keys();
        contents
            .map(|path| path.strip_prefix(&root).unwrap().display().to_string())
            .collect()
    }
}

fn card(volume: &str) -> Device {
    Device::Drive {
        volume: volume.to_owned(),
    }
}

fn open(library: LibraryId, volume: &str) -> Request {
    Request::OpenImport {
        device: card(volume),
        library,
    }
}

fn stage(view: &View) -> Option<&Stage> {
    view.import.as_ref().map(|import| &import.stage)
}

fn shoot(path: &Path, shade: u8) {
    let mut file = OpenOptions::new()
        .append(true)
        .open(photo(path, shade))
        .unwrap();
    file.write_all(&[shade]).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + TAKEN + Duration::from_secs(shade.into()))
        .unwrap();
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn states(view: &View) -> BTreeSet<String> {
    let states = view.shots.iter().map(|shot| format!("{:?}", shot.state));
    states.collect()
}

#[test]
fn a_card_is_copied_into_folders_by_day_and_then_known() {
    let mut desk = Desk::with_card(3);
    let before = desk.on_card();
    desk.open();
    assert_eq!(states(&desk.view), names(&["New"]));

    desk.copy(None, None).unwrap();
    desk.wait_for_copies(3);

    let expected = [0, 1, 2].map(|number| format!("{DAY}/IMG_{number}.jpg"));
    assert_eq!(desk.added(), BTreeSet::from(expected));
    assert_eq!(states(&desk.view), names(&["Copied"]));
    desk.view.wait_for_thumbnails(3);

    shoot(&desk.card().join("DCIM/IMG_9.jpg"), 9);
    desk.reopen();
    assert_eq!(states(&desk.view), names(&["Known", "New"]));
    assert_eq!(desk.view.shots[0].state, ShotState::New);
    fs::remove_file(desk.card().join("DCIM/IMG_9.jpg")).unwrap();
    assert_eq!(desk.on_card(), before);
}

#[test]
fn copies_go_into_a_chosen_folder_and_an_album() {
    let mut desk = Desk::with_card(2);
    desk.open();

    let album = Some(AlbumChoice::New(" Norway ".to_owned()));
    desk.copy(Some("Trips/Norway"), album).unwrap();
    desk.wait_for_copies(2);
    desk.view.wait_for_thumbnails(2);

    assert_eq!(
        desk.added(),
        names(&["Trips/Norway/IMG_0.jpg", "Trips/Norway/IMG_1.jpg"])
    );
    let all: Vec<_> = {
        let mut ids: Vec<_> = desk.view.items().iter().map(|item| item.id).collect();
        ids.sort();
        ids
    };
    desk.view.wait_until("filling the album", |view| {
        matches!(&view.albums[..], [Album { name, items, .. }] if name == "Norway" && *items == all)
    });
}

#[test]
fn only_a_folder_in_the_library_can_be_chosen() {
    let desk = Desk::with_card(0);
    let pictures = desk.bench.pictures();
    assert_eq!(
        desk.view.ask(Request::Locate(desk.library)),
        Ok(Response::Located(pictures.clone()))
    );
    fs::create_dir_all(pictures.join("Trips/Norway")).unwrap();
    fs::create_dir(pictures.join(".hidden")).unwrap();
    symlink(pictures.join("Trips"), desk.bench.beside("link")).unwrap();
    symlink(desk.card(), pictures.join("card")).unwrap();
    let choose = |folder: PathBuf| {
        let request = Request::ChooseFolder {
            library: desk.library,
            folder,
        };
        desk.view.ask(request).map(|response| {
            let Response::FolderChosen(folder) = response else {
                panic!("{response:?}");
            };
            PathBuf::from(folder)
        })
    };

    let link = desk.bench.beside("link");
    assert_eq!(choose(link.join("Norway")), Ok("Trips/Norway".into()));
    assert_eq!(choose(pictures.clone()), Ok(PathBuf::new()));
    for bad in [".hidden", "missing", "card", ".."] {
        assert!(choose(pictures.join(bad)).is_err(), "{bad}");
    }
}

#[test]
fn a_photo_that_is_on_the_card_twice_is_copied_once() {
    let mut desk = Desk::with_card(1);
    let original = desk.card().join("DCIM/IMG_0.jpg");
    fs::copy(&original, desk.card().join("DCIM/IMG_0 copy.jpg")).unwrap();
    desk.open();

    desk.copy(None, Some(AlbumChoice::New("Norway".to_owned())))
        .unwrap();
    desk.wait_for_copies(2);

    assert_eq!(desk.added().len(), 1);
    desk.view.wait_for_thumbnails(1);
    let id = desk.view.items()[0].id;
    desk.view.wait_until("filling the album", |view| {
        view.albums.iter().any(|album| album.items == [id])
    });
}

#[test]
fn a_photo_is_recognised_whatever_its_folder_name_or_date_became() {
    let mut desk = Desk::with_card(3);
    let pictures = desk.bench.pictures();
    for (number, place) in [(0, "a/b/IMG_0.jpg"), (1, "Norway/lake.jpg")] {
        let copy = pictures.join(place);
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        let content = fs::read(desk.card().join(format!("DCIM/IMG_{number}.jpg"))).unwrap();
        fs::write(copy, content).unwrap();
    }
    desk.view.wait_for_thumbnails(2);

    for _ in 0..2 {
        desk.reopen();
        let states: Vec<_> = desk.view.shots.iter().map(|shot| &shot.state).collect();
        assert_eq!(
            states,
            [&ShotState::New, &ShotState::Known, &ShotState::Known]
        );
    }
}

#[test]
fn a_damaged_copy_in_the_library_does_not_hide_the_photo() {
    let mut desk = Desk::with_card(1);
    let original = desk.card().join("DCIM/IMG_0.jpg");
    let taken = fs::metadata(&original).unwrap().modified().unwrap();
    let mut content = fs::read(&original).unwrap();
    *content.last_mut().unwrap() ^= 1;
    let copy = desk.bench.pictures().join("IMG_0.jpg");
    fs::write(&copy, &content).unwrap();
    let file = OpenOptions::new().append(true).open(&copy).unwrap();
    file.set_modified(taken).unwrap();
    desk.view.wait_for_thumbnails(1);

    desk.open();
    assert_eq!(states(&desk.view), names(&["New"]));
    desk.copy(None, None).unwrap();
    desk.wait_for_copies(1);
    desk.reopen();
    assert_eq!(states(&desk.view), names(&["Known"]));
    assert_eq!(fs::read(&copy).unwrap(), content);
}

#[test]
fn odd_names_and_dates_are_imported_like_all_others() {
    let mut desk = Desk::with_card(1);
    let odd = OsStr::from_bytes(b"bad\xff.jpg");
    shoot(&desk.card().join("DCIM").join(odd), 1);
    let old = desk.card().join("DCIM/old.jpg");
    shoot(&old, 2);
    let before_1970 = SystemTime::UNIX_EPOCH - Duration::from_secs(100);
    let file = OpenOptions::new().append(true).open(&old).unwrap();
    file.set_modified(before_1970).unwrap();

    desk.open();
    desk.copy(Some("Norway"), None).unwrap();
    desk.wait_for_copies(3);
    desk.view.wait_for_thumbnails(3);

    let norway = desk.bench.pictures().join("Norway");
    assert!(norway.join("bad\u{fffd}.jpg").is_file());
    let copied = fs::metadata(norway.join("old.jpg")).unwrap();
    assert_eq!(copied.modified().unwrap(), before_1970);
    for item in desk.view.items() {
        desk.view.ask(Request::Open(item.id)).unwrap();
    }
    desk.reopen();
    assert_eq!(states(&desk.view), names(&["Known"]));
}

#[test]
fn a_photo_that_left_the_library_is_missing_again() {
    let mut desk = Desk::with_card(3);
    desk.open();
    desk.copy(Some("Norway"), None).unwrap();
    desk.wait_for_copies(3);
    desk.view.wait_for_thumbnails(3);

    let norway = desk.bench.pictures().join("Norway");
    fs::remove_file(norway.join("IMG_2.jpg")).unwrap();
    desk.reopen();
    let states: Vec<_> = desk.view.shots.iter().map(|shot| &shot.state).collect();
    assert_eq!(
        states,
        [&ShotState::New, &ShotState::Known, &ShotState::Known]
    );
}

#[test]
fn nothing_is_imported_into_a_folder_that_lost_its_photos() {
    let mut desk = Desk::with_card(1);
    let pictures = desk.bench.pictures();
    shoot(&pictures.join("IMG_5.jpg"), 5);
    desk.view.wait_for_thumbnails(1);
    fs::remove_file(pictures.join("IMG_5.jpg")).unwrap();

    let refused = desk.view.ask(open(desk.library, "card"));
    assert_eq!(refused, Err(Problem::LibraryEmpty));
    assert!(desk.added().is_empty());
}

#[test]
fn a_file_that_cannot_be_read_does_not_stop_the_others() {
    let mut desk = Desk::with_card(3);
    desk.open();
    let locked = desk.card().join("DCIM/IMG_1.jpg");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    desk.copy(None, None).unwrap();
    desk.wait_for_copies(2);

    assert_eq!(desk.view.import.as_ref().unwrap().failed, 1);
    assert_eq!(desk.added().len(), 2);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
    desk.copy(None, None).unwrap();
    desk.wait_for_copies(3);
    assert_eq!(desk.added().len(), 3);
}

#[test]
fn stopping_keeps_what_was_copied_and_forgets_the_rest() {
    let mut desk = Desk::with_card(150);
    desk.open();
    desk.copy(None, None).unwrap();
    desk.view.wait_until("copying the first", |view| {
        view.import.as_ref().is_some_and(|import| import.copied > 0)
    });

    desk.view.ask(Request::StopCopying).unwrap();
    desk.reopen();

    let copied = desk.added().len();
    assert!(copied < 150, "stopping came too late");
    let known = desk.view.shots.iter();
    let known = known.filter(|shot| shot.state == ShotState::Known).count();
    assert_eq!(known, copied);
    assert_eq!(desk.view.import.as_ref().unwrap().left_over, 0);
}

#[test]
fn an_import_goes_on_after_the_service_or_the_importer_was_killed() {
    let mut desk = Desk::with_card(250);
    desk.open();
    desk.copy(Some("Norway"), None).unwrap();
    for round in 0..6_u64 {
        desk.view.wait_until("copying", |view| {
            view.import
                .as_ref()
                .is_some_and(|import| import.copied > 2 * round)
        });
        thread::sleep(Duration::from_millis(round * 3));
        if round % 2 == 0 {
            kill_importer(&desk.bench);
            desk.view.wait_until("noticing the crash", |view| {
                matches!(stage(view), Some(Stage::Failed(_)))
            });
        } else {
            desk.bench.kill_and_restart();
            desk.view = desk.bench.view();
            desk.view
                .wait_until("seeing the card", |view| !view.sources.is_empty());
        }
        desk.open();
        assert!(desk.view.import.as_ref().unwrap().left_over > 0);
        desk.view.ask(Request::ContinueCopying).unwrap();
    }
    desk.view.wait_until("finishing", |view| {
        view.import
            .as_ref()
            .is_some_and(|import| import.copied > 0 && import.copying.is_none())
    });

    let expected = (0..250).map(|number| format!("Norway/IMG_{number}.jpg"));
    assert_eq!(desk.added(), expected.collect());
    for number in 0..250 {
        let name = format!("IMG_{number}.jpg");
        assert_eq!(
            fs::read(desk.bench.pictures().join("Norway").join(&name)).unwrap(),
            fs::read(desk.card().join("DCIM").join(&name)).unwrap()
        );
    }
}

#[test]
fn an_import_works_after_the_running_program_was_replaced() {
    let mut desk = Desk::with(2, Bench::launch_copy);
    desk.bench.remove_program();
    desk.open();
    desk.copy(None, None).unwrap();
    desk.wait_for_copies(2);
    desk.view.wait_for_thumbnails(2);

    assert!(
        desk.view
            .items()
            .iter()
            .all(|item| matches!(item.thumbnail, Thumbnail::Ready { .. }))
    );
}

#[test]
fn an_unplugged_card_ends_the_import_and_keeps_the_choices() {
    let mut desk = Desk::with_card(1);
    desk.open();
    desk.computer.unplug("card");

    desk.view.wait_until("losing the card", |view| {
        stage(view) == Some(&Stage::Failed(Problem::Disconnected))
    });
    assert_eq!(desk.copy(None, None), Err(Problem::NoImport));
}

#[test]
fn leaving_ends_an_idle_import_but_lets_a_busy_one_finish() {
    let mut desk = Desk::with_card(40);
    desk.open();
    desk.view.ask(Request::LeaveImport).unwrap();
    desk.view
        .wait_until("closing the import", |view| view.import.is_none());

    desk.open();
    desk.copy(None, None).unwrap();
    let Desk { bench, view, .. } = desk;
    drop(view);
    wait_until("copying alone", || bench.contents().len() == 40);
    bench.view().wait_until("closing the import", |view| {
        stage(view) == Some(&Stage::Closed)
    });
}

#[test]
fn an_import_that_still_waits_can_be_left() {
    let mut desk = Desk::with_card(1);
    let unfinished = desk.bench.pictures().join(".blikk-import");
    fs::create_dir(&unfinished).unwrap();
    let last_import = File::open(&unfinished).unwrap();
    last_import.lock().unwrap();
    desk.view.ask(open(desk.library, "card")).unwrap();
    desk.view
        .wait_until("connecting", |view| stage(view) == Some(&Stage::Connecting));
    desk.view.ask(Request::LeaveImport).unwrap();
    drop(last_import);

    desk.view.wait_until("closing the import", |view| {
        assert!(matches!(stage(view), None | Some(Stage::Connecting)));
        view.import.is_none()
    });
}

#[test]
fn previews_are_drawn_without_touching_the_card() {
    let mut desk = Desk::with_card(2);
    let before = desk.on_card();
    desk.open();

    for shot in &desk.view.shots {
        let Ok(Response::Previewed(preview)) = desk.view.ask(Request::Preview(shot.id)) else {
            panic!("no preview");
        };
        assert!(image::open(preview).is_ok());
    }
    assert_eq!(desk.on_card(), before);
}

#[test]
fn a_photo_on_a_card_is_opened_where_it_is() {
    let mut desk = Desk::with_card(1);
    desk.open();

    let (opened, _) = desk.view.open_shot(desk.view.shots[0].id).unwrap();

    assert_eq!(opened.file, desk.card().join("DCIM/IMG_0.jpg"));
    assert_eq!(opened.display, opened.file);
}

#[test]
fn forgetting_the_library_ends_its_import() {
    let mut desk = Desk::with_card(60);
    desk.open();
    desk.copy(None, None).unwrap();

    desk.view.ask(Request::ForgetLibrary(desk.library)).unwrap();

    desk.view
        .wait_until("ending the import", |view| view.import.is_none());
}

#[test]
fn a_waiting_import_makes_room_for_another_card_or_library() {
    let mut desk = Desk::with_card(1);
    let other = desk.bench.beside("other");
    shoot(&other.join("DCIM/IMG_7.jpg"), 7);
    desk.computer.plug("other", "NIKON", false, &other);
    desk.view
        .wait_until("seeing both cards", |view| view.sources.len() == 2);

    desk.open();
    desk.open_from("other");
    desk.view.ask(Request::ForgetLibrary(desk.library)).unwrap();
    desk.library = desk.bench.add_library(&desk.view);
    desk.open();
}

#[test]
fn an_import_ends_when_the_app_closes_right_after_opening_it() {
    let mut desk = Desk::with_card(1);
    for _ in 0..20 {
        desk.view.leave_right_after(open(desk.library, "card"));
        wait_until("closing the import", || !has_importer(&desk.bench));
        thread::sleep(Duration::from_millis(10));
        desk.view = desk.bench.view();
        desk.view.wait_until("closing the import", |view| {
            !view.libraries.is_empty() && view.import.is_none()
        });
    }
}

#[test]
fn stopping_and_copying_again_at_any_moment_loses_nothing() {
    let mut desk = Desk::with_card(60);
    desk.open();
    let request = Request::CreateAlbum {
        name: "Norway".to_owned(),
        items: Vec::new(),
    };
    let Ok(Response::AlbumCreated(album)) = desk.view.ask(request) else {
        panic!("no album was created");
    };
    let album = || Some(AlbumChoice::Existing(album));
    for round in 0..25_u64 {
        desk.copy(None, album()).unwrap();
        thread::sleep(Duration::from_millis(round % 7));
        desk.view.ask(Request::StopCopying).unwrap();
    }
    desk.copy(None, album()).unwrap();

    desk.view.wait_until("copying the rest", |view| {
        states(view) == names(&["Copied"])
            && view
                .import
                .as_ref()
                .is_some_and(|import| import.copying.is_none())
    });
    assert_eq!(desk.view.import.as_ref().unwrap().copied, 60);
    let expected = (0..60).map(|number| format!("{DAY}/IMG_{number}.jpg"));
    assert_eq!(desk.added(), expected.collect());
    desk.view.wait_until("filling the album", |view| {
        view.albums.iter().any(|album| album.items.len() == 60)
    });
}

fn has_importer(bench: &Bench) -> bool {
    let found = Command::new("pgrep")
        .args(["-f", "blikk import", "-P"])
        .arg(bench.process().to_string())
        .output()
        .unwrap();
    found.status.success()
}

fn kill_importer(bench: &Bench) {
    let killed = Command::new("pkill")
        .args(["-KILL", "-f", "blikk import", "-P"])
        .arg(bench.process().to_string())
        .status()
        .unwrap();
    assert!(killed.success());
}

#[test]
fn a_full_disk_for_the_log_does_not_crash_a_helper() {
    for role in ["import", "worker"] {
        let mut helper = Command::new(env!("CARGO_BIN_EXE_blikk"))
            .arg(role)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(File::options().write(true).open("/dev/full").unwrap())
            .spawn()
            .unwrap();
        let mut orders = helper.stdin.take().unwrap();
        orders.write_all(b"this is not an order").unwrap();
        drop(orders);
        assert_eq!(helper.wait().unwrap().code(), Some(1), "{role}");
    }
}
