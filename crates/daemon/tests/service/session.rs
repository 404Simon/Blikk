#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the owner of a phone"
)]

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use blikk_core::import::{
    Copying, Device, Folder, Import, Shot, ShotId, ShotKind, ShotState, Stage,
};
use blikk_core::item::{LibraryId, LocalTime, Thumbnail};
use blikk_core::protocol::{Copy, Request, Response};
use blikk_import::emulator::android::SILENT;
use blikk_import::emulator::iphone::{Iphone, Trust};
use blikk_import::shelf::UNFINISHED;

use crate::bench::{Bench, View, photo, wait_until};

const PROGRAM: &str = "BLIKK_PROGRAM";
const PATIENCE: Duration = Duration::from_mins(20);
const FOLDER: &str = "Phone";
const MOST_TRIES: usize = 5;
const SAMPLES: usize = 8;
const KINDS: usize = 8;
const MOST_AT_ONCE: u64 = 3_000_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Connect,
    Unlock,
    Reconnect,
    Unplug,
}

trait Owner {
    fn please(&mut self, task: Task);
    fn tell(&mut self, words: &str);
}

type Gallery = Vec<(ShotId, ShotKind, LocalTime, u64)>;

struct Session<'a> {
    bench: &'a Bench,
    view: View,
    library: LibraryId,
    owner: &'a mut dyn Owner,
}

impl<'a> Session<'a> {
    fn start(bench: &'a Bench, patience: Duration, owner: &'a mut dyn Owner) -> Self {
        let view = bench.view().with_patience(patience);
        let library = bench.add_library(&view);
        Self {
            bench,
            view,
            library,
            owner,
        }
    }

    fn run(mut self) {
        self.connect();
        self.open();
        let before = self.gallery();
        self.describe();
        let samples = self.samples();
        self.preview(&samples);
        self.look_at(&samples);
        self.copy(&samples);
        self.inspect();
        let rest = self.unplug_while_copying();
        self.connect();
        self.open();
        assert!(self.gallery() == before, "the phone lists other photos now");
        for id in samples {
            assert_eq!(*self.state(id), ShotState::Known);
        }
        self.copy_the_rest(&rest);
        self.owner.tell("Everything worked");
    }

    fn connect(&mut self) {
        self.owner.please(Task::Connect);
        self.view
            .wait_until("seeing the phone", |view| !view.sources.is_empty());
        let source = &self.view.sources[0];
        let system = match source.device {
            Device::Iphone { .. } => "an iPhone",
            Device::Android { .. } => "an Android phone",
            Device::Drive { .. } => panic!("a drive is not a phone"),
        };
        let words = format!("Connected to {}, {system}", source.name);
        self.owner.tell(&words);
    }

    fn open(&mut self) {
        for _ in 0..MOST_TRIES {
            let before = self.view.arrivals;
            if self.reach() {
                break;
            }
            self.view
                .wait_until("seeing the phone again", |view| view.arrivals > before);
        }
        let start = Instant::now();
        self.view.wait_until("listing the phone", |view| {
            matches!(stage(view), Some(Stage::Ready | Stage::Failed(_)))
        });
        assert_eq!(stage(&self.view), Some(&Stage::Ready));
        assert!(!self.view.shots.is_empty(), "the phone has no photos");
        let words = format!(
            "Listed {} photos and videos in {:.1} s",
            self.view.shots.len(),
            start.elapsed().as_secs_f32()
        );
        self.owner.tell(&words);
    }

    fn reach(&mut self) -> bool {
        let device = self.view.sources[0].device.clone();
        let library = self.library;
        self.view.import = None;
        self.view
            .ask(Request::OpenImport { device, library })
            .unwrap();
        self.view.wait_until("reaching the phone", |view| {
            !matches!(stage(view), None | Some(Stage::Connecting))
        });
        let task = match stage(&self.view) {
            Some(Stage::Locked) => Task::Unlock,
            Some(Stage::Silent) => Task::Reconnect,
            Some(Stage::Failed(_)) => return false,
            _ => return true,
        };
        self.owner.please(task);
        self.view.wait_until("the phone to answer", |view| {
            !matches!(stage(view), Some(Stage::Locked | Stage::Silent))
        });
        !matches!(stage(&self.view), Some(Stage::Failed(_)))
    }

    fn gallery(&self) -> Gallery {
        let shots = self.view.shots.iter();
        shots
            .map(|shot| (shot.id, shot.kind, shot.taken, shot.bytes))
            .collect()
    }

    fn describe(&mut self) {
        let count = |kind| {
            let shots = self.view.shots.iter();
            shots.filter(|shot| shot.kind == kind).count()
        };
        let left_out = &self.import().left_out;
        let mut kinds: Vec<_> = left_out.kinds.iter().collect();
        kinds.sort_by_key(|(_, count)| Reverse(**count));
        kinds.truncate(KINDS);
        let words = format!(
            "{} photos, {} photos with a clip, {} videos, {} only in iCloud, {} unreadable, most other files: {:?}",
            count(ShotKind::Photo),
            count(ShotKind::Live),
            count(ShotKind::Video),
            left_out.only_in_icloud,
            left_out.unreadable.len(),
            kinds,
        );
        self.owner.tell(&words);
    }

    fn samples(&self) -> Vec<ShotId> {
        let newest = |kind| {
            let shots = self.view.shots.iter();
            shots.filter(move |shot| shot.kind == kind)
        };
        let mut videos: Vec<_> = newest(ShotKind::Video).collect();
        videos.sort_by_key(|video| video.bytes);
        newest(ShotKind::Photo)
            .take(SAMPLES)
            .chain(newest(ShotKind::Live).take(SAMPLES))
            .chain(videos.into_iter().take(SAMPLES))
            .map(|shot| shot.id)
            .collect()
    }

    fn preview(&mut self, shots: &[ShotId]) {
        let start = Instant::now();
        let mut slowest = Duration::ZERO;
        let mut failures = Vec::new();
        for id in shots {
            let asked = Instant::now();
            match self.view.ask(Request::Preview(*id)) {
                Ok(Response::Previewed(file)) => drop(image::open(file).unwrap()),
                Ok(other) => panic!("{other:?}"),
                Err(reason) => failures.push(format!("{:?}: {reason:?}", self.shot(*id).kind)),
            }
            slowest = slowest.max(asked.elapsed());
        }
        let words = format!(
            "Drew {} of {} previews in {:.1} s, the slowest took {:.1} s, failures: {:?}",
            shots.len() - failures.len(),
            shots.len(),
            start.elapsed().as_secs_f32(),
            slowest.as_secs_f32(),
            counted(&failures),
        );
        self.owner.tell(&words);
    }

    fn look_at(&mut self, shots: &[ShotId]) {
        let start = Instant::now();
        let mut bytes = 0;
        let mut failures = Vec::new();
        for id in shots {
            match self.view.open_shot(*id) {
                Ok((opened, _)) => bytes += opened.bytes,
                Err(reason) => failures.push(format!("{:?}: {reason:?}", self.shot(*id).kind)),
            }
        }
        let words = format!(
            "Opened {} of {} items in full, {} MB in {:.1} s, failures: {:?}",
            shots.len() - failures.len(),
            shots.len(),
            bytes / 1_000_000,
            start.elapsed().as_secs_f32(),
            counted(&failures),
        );
        self.owner.tell(&words);
    }

    fn ask_to_copy(&self, shots: &[ShotId]) {
        let copy = Copy {
            shots: shots.to_vec(),
            folder: Some(Folder::try_from(PathBuf::from(FOLDER)).unwrap()),
            album: None,
        };
        self.view.ask(Request::Copy(copy)).unwrap();
    }

    fn wait_until_copied(&mut self, shots: &[ShotId]) {
        self.view.wait_until("copying", |view| {
            let import = view.import.as_ref().unwrap();
            let is_over = import.copying.is_none() && are_settled(view, shots);
            is_over || matches!(import.stage, Stage::Failed(_))
        });
        assert_eq!(self.import().stage, Stage::Ready);
        let missing: Vec<_> = shots
            .iter()
            .map(|id| self.state(*id))
            .filter(|state| !matches!(state, ShotState::Copied | ShotState::Known))
            .collect();
        assert!(missing.is_empty(), "not copied: {missing:?}");
    }

    fn copy(&mut self, shots: &[ShotId]) {
        let start = Instant::now();
        self.ask_to_copy(shots);
        self.wait_until_copied(shots);
        let megabytes = shots.iter().map(|id| self.shot(*id).bytes).sum::<u64>() / 1_000_000;
        let words = format!(
            "Copied and verified {} items, {megabytes} MB in {:.1} s",
            shots.len(),
            start.elapsed().as_secs_f32()
        );
        self.owner.tell(&words);
    }

    fn inspect(&mut self) {
        let copies: BTreeSet<_> = fs::read_dir(self.bench.pictures().join(FOLDER))
            .unwrap()
            .map(|file| file.unwrap().path().with_extension(""))
            .collect();
        self.view.wait_until("drawing the copies", |view| {
            let is_drawn = |thumbnail| thumbnail != Thumbnail::Pending;
            view.items().len() >= copies.len()
                && view.items().iter().all(|item| is_drawn(item.thumbnail))
                && view
                    .libraries
                    .iter()
                    .all(|library| library.progress.is_none())
        });
        let items = self.view.items();
        assert_eq!(items.len(), copies.len(), "some live photos are split");
        let failed: Vec<_> = items
            .iter()
            .filter(|item| !matches!(item.thumbnail, Thumbnail::Ready { .. }))
            .map(|item| format!("{:?} {:?}", item.kind, item.thumbnail))
            .collect();
        let words = format!(
            "The library shows {} of {} copies, failures: {:?}",
            items.len() - failed.len(),
            items.len(),
            counted(&failed),
        );
        self.owner.tell(&words);
    }

    fn unplug_while_copying(&mut self) -> Vec<ShotId> {
        let mut bytes = 0;
        let new = self.view.shots.iter();
        let shots: Vec<_> = new
            .filter(|shot| shot.state == ShotState::New)
            .take_while(|shot| {
                bytes += shot.bytes;
                bytes <= MOST_AT_ONCE
            })
            .map(|shot| shot.id)
            .collect();
        if !shots.is_empty() {
            self.ask_to_copy(&shots);
            self.view.wait_until("copying the first bytes", |view| {
                let copying = view.import.as_ref().and_then(|import| import.copying);
                copying.is_some_and(|Copying { done_bytes, .. }| done_bytes > 0)
                    || are_settled(view, &shots)
            });
        }
        self.owner.please(Task::Unplug);
        let reason = |view: &View| match stage(view) {
            Some(Stage::Failed(reason)) => Some(reason.clone()),
            _ => None,
        };
        self.view.wait_until("losing the phone", |view| {
            view.sources.is_empty() && reason(view).is_some()
        });
        let words = format!("The import ended: {:?}", reason(&self.view).unwrap());
        self.owner.tell(&words);
        let unfinished = self.bench.pictures().join(UNFINISHED);
        wait_until("removing the unfinished copy", || {
            fs::read_dir(&unfinished).map_or(true, |files| files.count() == 0)
        });
        shots
    }

    fn copy_the_rest(&mut self, shots: &[ShotId]) {
        let left = self.import().left_over;
        if left == 0 {
            self.owner
                .tell("Everything was copied before the phone was unplugged");
            return;
        }
        let words = format!("Copying the {left} items that are left, this takes a few minutes");
        self.owner.tell(&words);
        self.view.ask(Request::ContinueCopying).unwrap();
        self.wait_until_copied(shots);
        let words = format!("Copied the {left} items that were left");
        self.owner.tell(&words);
    }

    fn import(&self) -> &Import {
        self.view.import.as_ref().unwrap()
    }

    fn shot(&self, ShotId(id): ShotId) -> &Shot {
        &self.view.shots[usize::try_from(id).unwrap()]
    }

    fn state(&self, id: ShotId) -> &ShotState {
        &self.shot(id).state
    }
}

fn counted(failures: &[String]) -> BTreeMap<&str, usize> {
    let mut counts = BTreeMap::new();
    for failure in failures {
        *counts.entry(failure.as_str()).or_default() += 1;
    }
    counts
}

fn are_settled(view: &View, shots: &[ShotId]) -> bool {
    shots.iter().all(|ShotId(id)| {
        let shot = &view.shots[usize::try_from(*id).unwrap()];
        !matches!(shot.state, ShotState::New | ShotState::Waiting)
    })
}

fn stage(view: &View) -> Option<&Stage> {
    view.import.as_ref().map(|import| &import.stage)
}

struct Person;

impl Owner for Person {
    fn please(&mut self, task: Task) {
        let words = match task {
            Task::Connect => {
                "Connect the phone with a cable and unlock it. Android: tap the USB notification and choose “File transfer”"
            }
            Task::Unlock => {
                "Unlock the phone. iPhone: tap “Trust”. Android: tap the USB notification and choose “File transfer”"
            }
            Task::Reconnect => {
                "The phone does not answer. Pull the cable out, connect it again and choose “File transfer”"
            }
            Task::Unplug => "Pull the cable out now",
        };
        writeln!(io::stdout(), "\n\u{7}>>> {words}\n").unwrap();
    }

    fn tell(&mut self, words: &str) {
        writeln!(io::stdout(), "    {words}").unwrap();
    }
}

struct Emulated<F> {
    obey: F,
    told: Vec<String>,
}

impl<F: FnMut(Task)> Owner for Emulated<F> {
    fn please(&mut self, task: Task) {
        (self.obey)(task);
    }

    fn tell(&mut self, words: &str) {
        self.told.push(words.to_owned());
    }
}

fn fill(camera: &Path) {
    for number in 0..12 {
        photo(&camera.join(format!("IMG_{number}.JPG")), number * 9);
    }
    for number in 0..12 {
        let film = camera.join(format!("IMG_10{number}.MOV"));
        fs::write(film, vec![number; 8_000_000]).unwrap();
    }
}

fn assert_has_worked(told: &[String]) {
    let has = |words: &str| told.iter().any(|told| told.contains(words));
    assert!(
        has("12 photos, 0 photos with a clip, 12 videos"),
        "{told:#?}"
    );
    assert!(has("Opened 16 of 16 items in full"), "{told:#?}");
    assert!(has("Copied and verified 16 items"), "{told:#?}");
    assert!(has("The library shows 8 of 16 copies"), "{told:#?}");
    assert!(has("The import ended: Disconnected"), "{told:#?}");
    assert!(has("Everything worked"), "{told:#?}");
}

#[test]
fn a_session_with_an_emulated_iphone_works() {
    let bench = Bench::start();
    fill(&bench.phone().join("DCIM/100APPLE"));
    let mut phone = None::<Iphone>;
    let mut owner = Emulated {
        obey: |task| match (task, &phone) {
            (Task::Connect, None) => phone = Some(bench.iphone()),
            (Task::Connect, Some(phone)) => phone.plug_in(),
            (Task::Unlock, Some(phone)) => phone.answer(Trust::Given),
            (Task::Unplug, Some(phone)) => phone.unplug(),
            (Task::Reconnect, _) | (Task::Unlock | Task::Unplug, None) => {
                panic!("there is no phone")
            }
        },
        told: Vec::new(),
    };
    Session::start(&bench, Duration::from_secs(20), &mut owner).run();
    assert_has_worked(&owner.told);
    assert!(!phone.unwrap().has_been_changed());
}

#[test]
fn a_session_with_an_emulated_android_phone_works() {
    let bench = Bench::prepare().with_phone().launch();
    let storage = bench.phone().with_extension("storage");
    fill(&storage.join("DCIM/Camera"));
    let silent = bench.phone().with_extension(SILENT);
    let mut owner = Emulated {
        obey: |task| match task {
            Task::Connect => symlink(&storage, bench.phone()).unwrap(),
            Task::Unlock => panic!("it is not locked"),
            Task::Reconnect => {
                fs::remove_file(&silent).unwrap();
                fs::remove_file(bench.phone()).unwrap();
                let (phone, storage) = (bench.phone(), storage.clone());
                thread::spawn(move || {
                    thread::sleep(Duration::from_secs(1));
                    symlink(storage, phone).unwrap();
                });
            }
            Task::Unplug => {
                fs::remove_file(bench.phone()).unwrap();
                fs::write(&silent, "").unwrap();
            }
        },
        told: Vec::new(),
    };
    Session::start(&bench, Duration::from_secs(20), &mut owner).run();
    assert_has_worked(&owner.told);
    assert!(!silent.exists());
}

#[test]
#[ignore = "it needs a real phone and its owner, run `just test-phone`"]
fn a_session_with_a_real_phone_works() {
    let program = PathBuf::from(env::var_os(PROGRAM).unwrap());
    let bench = Bench::prepare().with_real_phones(program).launch();
    Session::start(&bench, PATIENCE, &mut Person).run();
}
