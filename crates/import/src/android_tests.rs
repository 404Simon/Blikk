#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the owner of a phone"
)]

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::Device;
use blikk_core::scanned::Scanned;
use futures_timer::Delay;
use mtp_rs::mtp::{MtpDevice, UtcOffset};
use mtp_rs::ptp::ObjectPropertyCode;
use mtp_rs::virtual_device::{
    VirtualDeviceConfig, VirtualStorageConfig, force_operation_wedge, force_partial_read_caps,
    register_virtual_device, rekey_virtual_object, unregister_virtual_device,
};
use tempfile::TempDir;

use crate::android::{Android, ask_for_storages};
use crate::excerpt::Excerpt;
use crate::phone::Connected;
use crate::process::{Address, Failure, Previews};
use crate::shelf::Placing;
use crate::source::{Error, Extent, Moment, Obstacle, Source, SourceFile};
use crate::tests::{Desk, Library, NoPreviews, assemble, contents};

const TAKEN: Duration = Duration::from_secs(1_700_000_000);

struct Emulated {
    storage: TempDir,
    serial: &'static str,
    location: u64,
}

impl Emulated {
    fn new(serial: &'static str, files: &[(&str, &[u8])]) -> Self {
        Self::configured(serial, files, |_| {})
    }

    fn configured(
        serial: &'static str,
        files: &[(&str, &[u8])],
        configure: impl FnOnce(&mut VirtualDeviceConfig),
    ) -> Self {
        let storage = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = storage.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            let file = fs::File::options().append(true).open(&path).unwrap();
            file.set_modified(SystemTime::UNIX_EPOCH + TAKEN).unwrap();
        }
        let internal = VirtualStorageConfig {
            description: "Internal storage".to_owned(),
            capacity: 1 << 40,
            backing_dir: storage.path().to_owned(),
            read_only: false,
        };
        Self::with(serial, storage, vec![internal], configure)
    }

    fn with(
        serial: &'static str,
        storage: TempDir,
        storages: Vec<VirtualStorageConfig>,
        configure: impl FnOnce(&mut VirtualDeviceConfig),
    ) -> Self {
        let mut config = VirtualDeviceConfig {
            serial: serial.to_owned(),
            storages,
            dates_include_offset: true,
            ..VirtualDeviceConfig::default()
        };
        configure(&mut config);
        let device = register_virtual_device(&config);
        Self {
            storage,
            serial,
            location: device.location_id,
        }
    }

    fn open(&self) -> Android {
        let mut phone = Android::new(self.location);
        assert_eq!(phone.reach().unwrap(), None);
        phone
    }
}

impl Drop for Emulated {
    fn drop(&mut self) {
        unregister_virtual_device(self.location);
    }
}

fn usual() -> Scanned {
    Scanned::usual(&Device::Android { id: String::new() })
}

fn folders(phone: &mut Android, parent: &str) -> Vec<PathBuf> {
    phone.folders(Path::new(parent), &mut |_| Ok(())).unwrap()
}

fn list(phone: &mut Android) -> Vec<SourceFile> {
    let mut files = phone.list(&usual(), &mut |_| Ok(())).unwrap().files;
    files.sort_by(|one, other| one.path.cmp(&other.path));
    files
}

fn read(phone: &mut Android, file: &SourceFile) -> Result<Vec<u8>, Error> {
    let mut content = Vec::new();
    phone.read(file, &mut |moment| {
        if let Moment::Bytes(bytes) = moment {
            content.extend(bytes);
        }
        Ok(())
    })?;
    Ok(content)
}

#[test]
fn a_phone_lists_the_photos_of_its_camera() {
    let emulated = Emulated::new(
        "lists",
        &[
            ("DCIM/Camera/a.jpg", b"sea"),
            ("DCIM/Camera/a.srt", b"words"),
            ("DCIM/Screenshots/b.png", b"screen"),
            ("Pictures/b.HEIC", b"lake"),
            ("c.jpg", b"loose"),
            ("DCIM/.thumbnails/c.jpg", b"small"),
            ("Android/data/app/d.jpg", b"private"),
            ("Android/media/chat/e.mp4", b"film"),
            ("Music/f.mp3", b"song"),
        ],
    );
    let mut phone = emulated.open();
    let listing = phone.list(&usual(), &mut |_| Ok(())).unwrap();
    let mut paths: Vec<_> = listing.files.iter().map(|file| file.path.clone()).collect();
    paths.sort();

    assert_eq!(paths, [Path::new("Internal storage/DCIM/Camera/a.jpg")]);
    assert_eq!(listing.left_out.kinds, [("SRT".to_owned(), 1)].into());
    let taken = i64::try_from(TAKEN.as_nanos()).unwrap();
    assert!(
        listing
            .files
            .iter()
            .all(|file| file.modified == Some(taken))
    );
}

#[test]
fn the_chosen_folders_are_listed_on_every_storage() {
    let storage = tempfile::tempdir().unwrap();
    let files = [
        ("one", "DCIM/Camera/a.jpg"),
        ("one", "Android/media/chat/b.jpg"),
        ("one", "Android/media/chat/sent/c.jpg"),
        ("two", "DCIM/d.jpg"),
        ("two", "Android/media/chat/e.jpg"),
        ("two", "Trips/f.jpg"),
        ("two", ".cache/g.jpg"),
    ];
    for (name, file) in files {
        let path = storage.path().join(name).join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "sea").unwrap();
    }
    let storages = ["one", "two"].map(|name| VirtualStorageConfig {
        description: name.to_owned(),
        capacity: 1 << 30,
        backing_dir: storage.path().join(name),
        read_only: false,
    });
    let emulated = Emulated::with("chosen", storage, storages.to_vec(), |_| {});
    let mut phone = emulated.open();
    let top = ["Android", "DCIM", "Trips"].map(PathBuf::from);
    assert_eq!(folders(&mut phone, ""), top);
    assert_eq!(folders(&mut phone, "DCIM"), [Path::new("DCIM/Camera")]);
    assert_eq!(folders(&mut phone, "Gone"), Vec::<PathBuf>::new());

    let mut scanned = Scanned::default();
    scanned.set(Path::new("Android/media/chat"), true);
    scanned.set(Path::new("Android/media/chat/sent"), false);
    let listing = phone.list(&scanned, &mut |_| Ok(())).unwrap();
    let paths: BTreeSet<_> = listing.files.into_iter().map(|file| file.path).collect();
    let chosen = ["one", "two"].map(|name| Path::new(name).join("Android/media/chat"));
    let expected = [chosen[0].join("b.jpg"), chosen[1].join("e.jpg")];
    assert_eq!(paths, BTreeSet::from(expected));

    assert_eq!(folders(&mut phone, ""), top);
    let sent = [Path::new("Android/media/chat/sent")];
    assert_eq!(folders(&mut phone, "Android/media/chat"), sent);
}

#[test]
fn a_file_arrives_whole_with_the_same_fingerprint() {
    let content: Vec<_> = (0_u32..3_000_000).flat_map(u32::to_le_bytes).collect();
    let emulated = Emulated::new("whole", &[("DCIM/a.mp4", &content), ("DCIM/b.jpg", b"")]);
    let mut phone = emulated.open();
    let files = list(&mut phone);

    for (file, content) in files.iter().zip([content.as_slice(), b""]) {
        assert!(read(&mut phone, file).unwrap() == content);
        let on_disk = fs::File::open(
            emulated
                .storage
                .path()
                .join("DCIM")
                .join(file.path.file_name().unwrap()),
        );
        let expected = Fingerprint::of_file(&on_disk.unwrap()).unwrap();
        assert_eq!(phone.fingerprint(file).unwrap(), expected);
    }
}

#[test]
fn a_stopped_copy_leaves_the_phone_usable() {
    let content = vec![7; 30_000_000];
    let emulated = Emulated::new(
        "stopped",
        &[("DCIM/a.mp4", &content), ("DCIM/b.jpg", b"sea")],
    );
    let mut phone = emulated.open();
    let files = list(&mut phone);

    let stopped = phone.read(&files[0], &mut |_| Err(Error::Cancelled));
    assert!(matches!(stopped, Err(Error::Cancelled)));
    assert_eq!(read(&mut phone, &files[1]).unwrap(), b"sea");
}

fn files_in(folder: &Path) -> BTreeMap<PathBuf, (SystemTime, Vec<u8>)> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let modified = path.metadata().unwrap().modified().unwrap();
        let content = if path.is_dir() {
            files.extend(files_in(&path));
            Vec::new()
        } else {
            fs::read(&path).unwrap()
        };
        files.insert(path, (modified, content));
    }
    files
}

#[test]
fn everything_an_import_does_leaves_the_phone_as_it_was() {
    let emulated = Emulated::new(
        "unchanged",
        &[
            ("DCIM/a.jpg", b"sea"),
            ("DCIM/b.mp4", b"waves"),
            ("DCIM/notes.txt", b"milk"),
        ],
    );
    let before = files_in(emulated.storage.path());
    let mut phone = emulated.open();
    assert_eq!(phone.reach().unwrap(), None);
    let files = list(&mut phone);
    assert_eq!(files.len(), 2);
    for file in &files {
        for extent in [
            Extent::Beginning,
            Extent::Enough,
            Extent::Part { at: 1, length: 1 },
        ] {
            drop(phone.preview(file, extent));
        }
        phone.fingerprint(file).unwrap();
        phone
            .read(file, &mut |_| Err(Error::Cancelled))
            .unwrap_err();
        read(&mut phone, file).unwrap();
    }
    drop(phone);
    assert_eq!(files_in(emulated.storage.path()), before);
}

#[test]
fn a_photo_is_found_again_when_the_phone_renumbers_its_files() {
    let emulated = Emulated::new("renumbered", &[("DCIM/Camera/a.jpg", b"sea")]);
    let mut phone = emulated.open();
    let files = list(&mut phone);
    rekey_virtual_object(emulated.serial, Path::new("DCIM/Camera/a.jpg")).unwrap();

    assert_eq!(read(&mut phone, &files[0]).unwrap(), b"sea");
    assert_eq!(
        phone.preview(&files[0], Extent::Enough).unwrap(),
        Excerpt::whole(b"sea".to_vec())
    );
}

#[test]
fn a_photo_that_was_edited_on_the_phone_is_refused() {
    let emulated = Emulated::new("edited", &[("DCIM/a.jpg", b"sea")]);
    let mut phone = emulated.open();
    let files = list(&mut phone);
    fs::write(emulated.storage.path().join("DCIM/a.jpg"), b"sky").unwrap();

    assert!(matches!(read(&mut phone, &files[0]), Err(Error::Changed)));
}

#[test]
fn a_photo_that_is_edited_while_it_is_copied_is_refused() {
    let content = vec![7; 1_000_000];
    let emulated = Emulated::new("overwritten", &[("DCIM/a.mp4", &content)]);
    let mut phone = emulated.open();
    let files = list(&mut phone);
    let original = emulated.storage.path().join("DCIM/a.mp4");

    let copied = phone.read(&files[0], &mut |_| {
        fs::write(&original, vec![8; content.len()]).unwrap();
        Ok(())
    });
    assert!(matches!(copied, Err(Error::Changed)), "{copied:?}");
}

#[test]
fn a_photo_that_became_shorter_is_not_compared() {
    let emulated = Emulated::new(
        "shortened",
        &[("DCIM/a.jpg", b"sea"), ("DCIM/b.jpg", b"lake")],
    );
    let mut phone = emulated.open();
    let files = list(&mut phone);
    for (file, content) in files.iter().zip(["se", ""]) {
        let original = emulated
            .storage
            .path()
            .join("DCIM")
            .join(file.path.file_name().unwrap());
        fs::write(original, content).unwrap();
        let fingerprint = phone.fingerprint(file);
        assert!(
            matches!(fingerprint, Err(Error::Changed)),
            "{fingerprint:?}"
        );
    }
}

#[test]
fn two_storages_with_one_name_stay_apart() {
    let storage = tempfile::tempdir().unwrap();
    let storages = ["one", "two"].map(|name| {
        let folder = storage.path().join(name);
        fs::create_dir_all(folder.join("DCIM")).unwrap();
        fs::write(folder.join("DCIM/a.jpg"), name).unwrap();
        VirtualStorageConfig {
            description: "SD card".to_owned(),
            capacity: 1 << 30,
            backing_dir: folder,
            read_only: true,
        }
    });
    let emulated = Emulated::with("storages", storage, storages.into(), |_| {});
    let mut phone = emulated.open();
    let files = list(&mut phone);

    let read: Vec<_> = files
        .iter()
        .map(|file| read(&mut phone, file).unwrap())
        .collect();
    assert_eq!(files.len(), 2);
    assert!(read.contains(&b"one".to_vec()) && read.contains(&b"two".to_vec()));
}

#[test]
fn a_time_without_a_zone_is_the_one_on_the_clock_here() {
    let here = jiff::tz::TimeZone::system()
        .to_offset(jiff::Timestamp::new(i64::try_from(TAKEN.as_secs()).unwrap(), 0).unwrap());
    let minutes = i16::try_from(here.seconds() / 60).unwrap();
    let emulated = Emulated::configured("zoneless", &[("DCIM/a.jpg", b"sea")], |config| {
        config.utc_offset = UtcOffset::from_minutes(minutes).unwrap();
        config.dates_include_offset = false;
    });
    let taken = i64::try_from(TAKEN.as_nanos()).unwrap();

    assert_eq!(list(&mut emulated.open())[0].modified, Some(taken));
}

#[test]
fn a_phone_that_stops_answering_ends_the_import() {
    let emulated = Emulated::new("wedged", &[("DCIM/a.jpg", b"sea")]);
    let mut phone = emulated.open();
    assert!(force_operation_wedge(emulated.serial));

    let error = phone.list(&usual(), &mut |_| Ok(())).unwrap_err();
    assert!(matches!(error, Error::Unresponsive) && error.ends_the_import());
}

#[test]
fn a_phone_that_does_not_answer_yet_is_asked_again() {
    let emulated = Emulated::new("waking up", &[("DCIM/a.jpg", b"sea")]);
    let mut phone = emulated.open();
    assert!(force_operation_wedge(emulated.serial));

    assert_eq!(phone.reach().unwrap(), Some(Obstacle::Silent));
    assert_eq!(phone.reach().unwrap(), None);
    assert_eq!(list(&mut phone).len(), 1);
}

#[test]
fn a_phone_that_answers_late_is_silent_until_then() {
    let emulated = Emulated::new("slow", &[("DCIM/a.jpg", b"sea")]);
    let location = emulated.location;
    let mut phone = Android::new(location);
    phone.reaching = Box::pin(async move {
        Delay::new(Duration::from_millis(2500)).await;
        ask_for_storages(MtpDevice::open_by_location(location).await?).await
    });

    assert_eq!(phone.reach().unwrap(), Some(Obstacle::Silent));
    assert_eq!(phone.reach().unwrap(), None);
    assert_eq!(list(&mut phone).len(), 1);
}

#[test]
fn a_phone_is_connected_until_it_is_unplugged() {
    let emulated = Emulated::new("unplugged", &[]);
    let phone = emulated.open();

    assert!(phone.is_connected());
    drop(emulated);
    assert!(!phone.is_connected());
}

#[test]
fn the_preview_of_a_large_video_is_a_part_of_it() {
    let film = [
        [20_000_000_u32.to_be_bytes(), *b"mdat"].concat(),
        vec![7; 19_999_992],
        [12_u32.to_be_bytes(), *b"moov"].concat(),
        b"last".to_vec(),
    ]
    .concat();
    let emulated = Emulated::new("film", &[("DCIM/a.mp4", &film)]);
    let mut phone = emulated.open();
    let files = list(&mut phone);
    let preview = tempfile::NamedTempFile::new().unwrap();

    let excerpt = phone.preview(&files[0], Extent::Enough).unwrap();
    excerpt.write_to(preview.as_file()).unwrap();

    let drawn = fs::read(preview).unwrap();
    assert_eq!(drawn.len(), film.len());
    assert!(drawn.starts_with(&film[..1_000_000]));
    assert!(drawn.ends_with(&film[film.len() - 12..]));
    assert_ne!(drawn, film);
}

#[test]
fn the_beginning_of_a_photo_is_enough_to_ask_for() {
    let photo: Vec<u8> = (0..=u8::MAX).cycle().take(3_000_000).collect();
    let emulated = Emulated::new(
        "beginning",
        &[("DCIM/a.jpg", &photo), ("DCIM/b.jpg", b"sea")],
    );
    let mut phone = emulated.open();
    let files = list(&mut phone);

    for (file, expected) in files.iter().zip([&photo[..128 * 1024], b"sea"]) {
        let excerpt = phone.preview(file, Extent::Beginning).unwrap();
        assert_eq!(excerpt, Excerpt::whole(expected.to_vec()));
    }
}

#[test]
fn a_part_of_a_file_is_read_from_where_it_starts() {
    let content: Vec<u8> = (0..=u8::MAX).cycle().take(3_000_000).collect();
    let emulated = Emulated::new("parts", &[("DCIM/a.mp4", &content)]);
    let mut phone = emulated.open();
    let file = list(&mut phone).remove(0);

    assert_eq!(assemble(&mut phone, &file, 1_100_000), content);
}

struct Curious {
    waiting: Option<SourceFile>,
    seen: Vec<Excerpt>,
}

impl Previews for Curious {
    fn next(&mut self) -> Option<(SourceFile, Extent)> {
        Some((self.waiting.take()?, Extent::Enough))
    }

    fn show(&mut self, excerpt: Result<Excerpt, Failure>) {
        self.seen.push(excerpt.unwrap());
    }
}

#[test]
fn a_preview_does_not_wait_for_a_large_copy() {
    let film: Vec<u8> = (0..=u8::MAX).cycle().take(60_000_000).collect();
    let emulated = Emulated::new(
        "meanwhile",
        &[("DCIM/a.mp4", &film), ("DCIM/b.jpg", b"sea")],
    );
    let mut phone = emulated.open();
    let files = list(&mut phone);
    let mut copied = Vec::<u8>::new();
    let mut seen_after = None;

    phone
        .read(&files[0], &mut |moment| {
            match moment {
                Moment::Bytes(bytes) => copied.extend(bytes),
                Moment::Pause(phone) if seen_after.is_none() => {
                    let preview = phone.preview(&files[1], Extent::Enough)?;
                    assert_eq!(preview, Excerpt::whole(b"sea".to_vec()));
                    seen_after = Some(copied.len());
                }
                Moment::Pause(_) => {}
            }
            Ok(())
        })
        .unwrap();

    assert!(seen_after.unwrap() < film.len() / 2);
    assert!(copied == film, "the copy is damaged");
}

#[test]
fn previews_are_answered_during_and_right_after_a_copy() {
    let film = vec![7; 60_000_000];
    for (name, size) in [("during", film.len()), ("after", 10)] {
        let emulated = Emulated::new(
            name,
            &[("DCIM/a.mp4", &film[..size]), ("DCIM/b.jpg", b"sea")],
        );
        let library = Library::with(&[]);
        let address = Address::Android {
            location: emulated.location,
        };
        let mut desk = Desk::at(address, &library);
        let on_progress = &mut |_| ControlFlow::Continue(());
        desk.remote()
            .reach(&mut |_| ControlFlow::Break(()))
            .unwrap();
        let mut files = desk.remote().list(usual(), on_progress).unwrap().files;
        files.sort_by(|one, other| one.path.cmp(&other.path));
        let mut curious = Curious {
            waiting: files.pop(),
            seen: Vec::new(),
        };

        let fetched = desk
            .remote()
            .fetch(files, on_progress, &mut curious)
            .unwrap();

        assert_eq!(
            fs::metadata(&fetched[0]).unwrap().len(),
            u64::try_from(size).unwrap()
        );
        assert_eq!(
            curious.seen.len() + usize::from(curious.waiting.is_some()),
            1
        );
        assert!(size == 10 || curious.waiting.is_none());
        desk.close();
    }
}

#[test]
fn storages_without_a_usable_name_stay_apart() {
    let storage = tempfile::tempdir().unwrap();
    let storages = [("one", "/"), ("two", ""), ("three", "Storage")].map(|(name, description)| {
        let folder = storage.path().join(name);
        fs::create_dir_all(folder.join("DCIM")).unwrap();
        fs::write(folder.join("DCIM/a.jpg"), name).unwrap();
        VirtualStorageConfig {
            description: description.to_owned(),
            capacity: 1 << 30,
            backing_dir: folder,
            read_only: true,
        }
    });
    let emulated = Emulated::with("unnamed", storage, storages.into(), |_| {});
    let mut phone = emulated.open();
    let files = list(&mut phone);

    let read: BTreeSet<_> = files
        .iter()
        .map(|file| read(&mut phone, file).unwrap())
        .collect();
    assert_eq!(read, ["one", "two", "three"].map(Vec::from).into());
}

#[test]
fn phones_without_a_serial_number_stay_apart() {
    let phones = [(); 2].map(|()| Emulated::new("", &[("DCIM/a.jpg", b"sea")]));
    let connected: HashSet<_> = MtpDevice::list_devices()
        .unwrap()
        .into_iter()
        .filter(|device| {
            phones
                .iter()
                .any(|phone| phone.location == device.location_id)
        })
        .map(|device| Connected::from(device).device)
        .collect();

    assert_eq!(connected.len(), 2);
}

#[test]
fn a_phone_that_lists_no_dates_is_read_all_the_same() {
    let emulated = Emulated::configured("dateless", &[("DCIM/a.jpg", b"sea")], |config| {
        config.prop_list_declined_properties = vec![ObjectPropertyCode::DateModified];
    });
    let mut phone = emulated.open();
    let files = list(&mut phone);

    assert_eq!(files[0].modified, None);
    assert_eq!(read(&mut phone, &files[0]).unwrap(), b"sea");
}

#[test]
fn a_phone_that_answers_in_small_pieces_gives_the_same_fingerprint() {
    let content: Vec<_> = (0_u32..40_000).flat_map(u32::to_le_bytes).collect();
    let emulated = Emulated::new("pieces", &[("DCIM/a.mp4", &content)]);
    let mut phone = emulated.open();
    let files = list(&mut phone);
    assert!(force_partial_read_caps(emulated.serial, vec![100, 7, 5000]));

    let on_disk = fs::File::open(emulated.storage.path().join("DCIM/a.mp4")).unwrap();
    let expected = Fingerprint::of_file(&on_disk).unwrap();
    assert_eq!(phone.fingerprint(&files[0]).unwrap(), expected);
}

#[test]
fn listing_a_large_folder_can_be_stopped_halfway() {
    let names: Vec<_> = (0..50).map(|number| format!("DCIM/{number}.jpg")).collect();
    let files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), b"sea".as_slice()))
        .collect();
    let emulated = Emulated::new("stopped listing", &files);
    let mut phone = emulated.open();
    let mut seen = 0;
    let stopped = phone.list(&usual(), &mut |_| {
        seen += 1;
        if seen == 10 {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    });

    assert!(matches!(stopped, Err(Error::Cancelled)));
    assert_eq!(seen, 10);
    assert_eq!(list(&mut phone).len(), 50);
}

#[test]
fn a_missing_phone_is_disconnected() {
    let mut phone = Android::new(1);
    for _ in 0..2 {
        assert!(matches!(phone.reach(), Err(Error::Disconnected)));
    }
}

#[test]
fn a_phone_is_imported_by_a_confined_process() {
    let emulated = Emulated::new("confined", &[("DCIM/a.jpg", b"sea")]);
    let library = Library::with(&[]);
    let mut desk = Desk::at(
        Address::Android {
            location: emulated.location,
        },
        &library,
    );
    let on_progress = &mut |_| ControlFlow::Continue(());
    let on_obstacle = &mut |obstacle| panic!("{obstacle:?}");
    desk.remote().reach(on_obstacle).unwrap();
    let files = desk.remote().list(usual(), on_progress).unwrap().files;
    assert_eq!(
        desk.remote()
            .preview(files[0].clone(), Extent::Enough)
            .unwrap(),
        Excerpt::whole(b"sea".to_vec())
    );
    let fetched = desk
        .remote()
        .fetch(files, on_progress, &mut NoPreviews)
        .unwrap();
    let placing = Placing {
        fetched: fetched[0].clone(),
        name: "a.jpg".into(),
        twins: Vec::new(),
    };
    desk.remote().place(vec![placing], "trip".into()).unwrap();

    desk.close();
    assert_eq!(library.contents(), contents(&[("trip/a.jpg", "sea")]));
}
