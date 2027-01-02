#![expect(
    clippy::disallowed_methods,
    reason = "these tests act as the owner of a phone"
)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, SystemTime};

use proptest::prelude::*;
use tempfile::TempDir;

use crate::emulator::iphone::{Iphone as Emulated, NAME, Trust, UDID};
use crate::excerpt::Excerpt;
use crate::phone::Connected;
use crate::tests::assemble;

use super::muxer::Event;
use super::watch::watch_at;
use super::*;
use blikk_core::import::Device;

const TAKEN: Duration = Duration::from_nanos(1_700_000_000_123_456_789);
const TIMEOUT: Duration = Duration::from_secs(10);

struct Bench {
    phone: Emulated,
    home: TempDir,
}

impl Bench {
    fn new(files: &[(&str, &[u8])]) -> Self {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let storage = home.path().join("phone");
        fs::create_dir(&storage).unwrap();
        let phone = Emulated::start(&home.path().join("usbmuxd"), &storage).unwrap();
        let bench = Self { phone, home };
        for (path, content) in files {
            bench.write(path, content);
        }
        bench
    }

    fn write(&self, path: &str, content: &[u8]) {
        let path = self.storage(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        let file = fs::File::options().append(true).open(&path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + TAKEN).unwrap();
    }

    fn trusted(files: &[(&str, &[u8])]) -> Self {
        let bench = Self::new(files);
        bench.phone.answer(Trust::Given);
        bench
    }

    fn muxer(&self) -> Muxer {
        Muxer::at(&self.home.path().join("usbmuxd"))
    }

    fn storage(&self, path: &str) -> PathBuf {
        self.home.path().join("phone").join(path)
    }

    fn locked(&self) -> Iphone {
        let Event::Arrived { udid, device } = self.muxer().listen().unwrap().next().unwrap() else {
            panic!("the phone is not connected");
        };
        Iphone::at(self.muxer(), udid, device)
    }

    fn open(&self) -> Iphone {
        let mut phone = self.locked();
        assert_eq!(phone.reach().unwrap(), None);
        phone
    }
}

fn watch(muxer: Muxer) -> Receiver<Vec<Connected>> {
    let (changes, seen) = mpsc::channel();
    thread::spawn(move || {
        let Err(error) = watch_at(&muxer, &mut |phones| drop(changes.send(phones.to_vec())));
        drop(error);
    });
    seen
}

fn list(phone: &mut Iphone) -> Listing {
    let mut listing = phone.list(&Scanned::everything(), &mut |_| Ok(())).unwrap();
    listing
        .files
        .sort_by(|one, other| one.path.cmp(&other.path));
    listing
}

fn sizes(seen: &Receiver<Vec<Connected>>) -> usize {
    seen.recv_timeout(TIMEOUT).unwrap().len()
}

#[test]
fn a_phone_lists_its_camera_roll_and_names_the_rest() {
    let bench = Bench::trusted(&[
        ("DCIM/100APPLE/IMG_0001.HEIC", b"sea"),
        ("DCIM/100APPLE/IMG_0001.MOV", b"film"),
        ("DCIM/100APPLE/IMG_0001.AAE", b"edit"),
        ("DCIM/101APPLE/IMG_1000.DNG", b"raw"),
        ("DCIM/101APPLE/IMG_1001.HEIC", b""),
        ("DCIM/.MISC/hidden.jpg", b"hidden"),
        ("PhotoData/CPLAssets/group1/7C79.JPG", b"from the iPad"),
        ("Downloads/book.jpg", b"elsewhere"),
    ]);
    let mut phone = bench.open();
    let listing = list(&mut phone);

    let paths: Vec<_> = listing.files.iter().map(|file| &file.path).collect();
    assert_eq!(
        paths,
        [
            Path::new("DCIM/100APPLE/IMG_0001.HEIC"),
            Path::new("DCIM/100APPLE/IMG_0001.MOV"),
            Path::new("DCIM/101APPLE/IMG_1000.DNG"),
            Path::new("PhotoData/CPLAssets/group1/7C79.JPG"),
        ]
    );
    assert_eq!(listing.left_out.kinds, [("AAE".to_owned(), 1)].into());
    assert_eq!(listing.left_out.only_in_icloud, 1);
    assert_eq!(listing.left_out.unreadable.len(), 0);
    let taken = i64::try_from(TAKEN.as_nanos()).unwrap();
    assert!(
        listing
            .files
            .iter()
            .all(|file| file.modified == Some(taken))
    );
    assert_eq!(
        whole(&mut phone, &listing.files[1]).unwrap(),
        Excerpt::whole(b"film".to_vec())
    );
    assert!(!bench.phone.has_been_changed());
    assert_eq!(bench.phone.opened_files(), 0);
}

#[test]
fn a_phone_without_photos_is_empty() {
    let bench = Bench::trusted(&[]);
    assert_eq!(list(&mut bench.open()), Listing::default());
}

#[test]
fn a_new_phone_waits_until_this_computer_is_trusted() {
    let bench = Bench::new(&[("DCIM/100APPLE/a.jpg", b"sea")]);
    bench.phone.lock(true);
    let mut phone = bench.locked();
    assert_eq!(phone.reach().unwrap(), Some(Obstacle::Locked));
    bench.phone.lock(false);
    assert_eq!(phone.reach().unwrap(), Some(Obstacle::Locked));
    bench.phone.answer(Trust::Given);

    assert_eq!(phone.reach().unwrap(), None);
    assert_eq!(list(&mut phone).files.len(), 1);
    bench.phone.answer(Trust::Denied);
    assert_eq!(list(&mut bench.open()).files.len(), 1);
}

#[test]
fn a_phone_that_is_not_allowed_to_trust_says_so() {
    let bench = Bench::new(&[]);
    bench.phone.answer(Trust::Denied);
    assert!(matches!(bench.locked().reach(), Err(Error::Untrusted)));
}

#[test]
fn a_phone_that_forgot_this_computer_is_asked_again() {
    let bench = Bench::trusted(&[("DCIM/100APPLE/a.jpg", b"sea")]);
    drop(bench.open());
    bench.phone.forget_hosts();
    bench.phone.answer(Trust::Asked);

    let mut phone = bench.locked();
    assert_eq!(phone.reach().unwrap(), Some(Obstacle::Locked));
    bench.phone.answer(Trust::Given);
    assert_eq!(phone.reach().unwrap(), None);
}

#[test]
fn a_known_phone_waits_until_its_screen_is_unlocked() {
    let bench = Bench::trusted(&[("DCIM/100APPLE/a.jpg", b"sea")]);
    drop(bench.open());
    bench.phone.lock(true);
    let mut phone = bench.locked();
    assert_eq!(phone.reach().unwrap(), Some(Obstacle::Locked));
    bench.phone.lock(false);
    assert_eq!(phone.reach().unwrap(), None);
}

#[test]
fn a_phone_that_locks_later_still_hands_out_its_photos() {
    let bench = Bench::trusted(&[("DCIM/100APPLE/a.jpg", b"sea")]);
    let mut phone = bench.open();
    bench.phone.lock(true);
    let files = list(&mut phone).files;
    assert_eq!(
        whole(&mut phone, &files[0]).unwrap(),
        Excerpt::whole(b"sea".to_vec())
    );
}

#[test]
fn a_photo_that_changed_or_disappeared_is_not_copied() {
    let bench = Bench::trusted(&[
        ("DCIM/100APPLE/a.jpg", b"sea"),
        ("DCIM/100APPLE/b.jpg", b"lake"),
        ("DCIM/100APPLE/c.jpg", b"hill"),
    ]);
    let mut phone = bench.open();
    let files = list(&mut phone).files;
    fs::write(bench.storage("DCIM/100APPLE/a.jpg"), b"new").unwrap();
    fs::remove_file(bench.storage("DCIM/100APPLE/b.jpg")).unwrap();

    for gone in &files[..2] {
        let read = whole(&mut phone, gone);
        assert!(matches!(read, Err(Error::Changed)), "{read:?}");
    }
    assert!(matches!(phone.fingerprint(&files[1]), Err(Error::Changed)));
    assert_eq!(
        whole(&mut phone, &files[2]).unwrap(),
        Excerpt::whole(b"hill".to_vec())
    );
}

#[test]
fn a_photo_that_changed_without_a_new_date_is_not_copied() {
    let bench = Bench::trusted(&[("DCIM/100APPLE/a.jpg", b"sea")]);
    let mut phone = bench.open();
    let files = list(&mut phone).files;
    bench.write("DCIM/100APPLE/a.jpg", b"a longer sea");

    let read = whole(&mut phone, &files[0]);
    assert!(matches!(read, Err(Error::Changed)), "{read:?}");
}

#[test]
fn what_is_neither_file_nor_folder_is_named() {
    let bench = Bench::trusted(&[("DCIM/100APPLE/a.jpg", b"sea")]);
    let link = bench.storage("DCIM/100APPLE/link.jpg");
    symlink(bench.storage("DCIM/100APPLE/a.jpg"), link).unwrap();

    let listing = list(&mut bench.open());
    assert_eq!(listing.files.len(), 1);
    let link = Path::new("DCIM/100APPLE/link.jpg");
    assert_eq!(listing.left_out.unreadable, [link]);
}

#[test]
fn a_new_pairing_is_stored_with_everything_other_programs_need() {
    let bench = Bench::trusted(&[]);
    drop(bench.open());
    let record = bench.muxer().record(UDID).unwrap().unwrap();
    let record: Dictionary = plist::from_bytes(&record).unwrap();
    for key in [
        "DeviceCertificate",
        "EscrowBag",
        "HostCertificate",
        "HostID",
        "HostPrivateKey",
        "RootCertificate",
        "RootPrivateKey",
        "SystemBUID",
        "WiFiMACAddress",
    ] {
        assert!(record.contains_key(key), "{key}");
    }
}

#[test]
fn a_pairing_that_cannot_be_read_is_never_replaced() {
    let bench = Bench::trusted(&[]);
    let damaged = Dictionary::from_iter([("HostID", "another program")]);
    bench.muxer().save(UDID, 1, &damaged).unwrap();
    let before = bench.muxer().record(UDID).unwrap();

    let refused = bench.locked().reach();
    assert!(matches!(refused, Err(Error::Unreadable(_))), "{refused:?}");
    assert_eq!(bench.muxer().record(UDID).unwrap(), before);
}

#[test]
fn two_phones_are_kept_apart() {
    let bench = Bench::new(&[]);
    let seen = watch(bench.muxer());
    assert_eq!(sizes(&seen), 1);
    bench.phone.plug_in_another("another");
    let both = seen.recv_timeout(TIMEOUT).unwrap();
    let names: Vec<_> = both.iter().map(|phone| phone.name.as_str()).collect();
    assert_eq!(names, [NAME, "iPhone"]);
    bench.phone.unplug();
    let left = seen.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(left, both[1..]);
}

#[test]
fn a_cancelled_copy_leaves_the_phone_usable() {
    let film = vec![7; 5_000_000];
    let bench = Bench::trusted(&[("DCIM/100APPLE/a.mov", &film)]);
    let mut phone = bench.open();
    let files = list(&mut phone).files;
    for _ in 0..3 {
        let read = phone.read(&files[0], &mut |_| Err(Error::Cancelled));
        assert!(matches!(read, Err(Error::Cancelled)));
    }
    assert_eq!(whole(&mut phone, &files[0]).unwrap(), Excerpt::whole(film));
    assert_eq!(bench.phone.opened_files(), 0);
}

#[test]
fn a_disconnected_phone_ends_the_import() {
    let film = vec![7; 5_000_000];
    let bench = Bench::trusted(&[("DCIM/100APPLE/a.mov", &film)]);
    let mut phone = bench.open();
    let files = list(&mut phone).files;
    let read = phone.read(&files[0], &mut |_| {
        bench.phone.unplug();
        Ok(())
    });

    assert!(matches!(read, Err(Error::Disconnected)), "{read:?}");
    assert!(matches!(phone.reach(), Err(Error::Disconnected)));
}

#[test]
fn a_preview_starts_with_the_largest_thumbnail() {
    let bench = Bench::trusted(&[
        ("DCIM/100APPLE/a.MOV", b"film"),
        ("DCIM/100APPLE/b.MOV", b"film"),
        ("DCIM/100APPLE/d.MOV", b"film"),
        (
            "PhotoData/Thumbnails/VideoKeyFrames/DCIM/100APPLE/d.MOV/LocalVideoKeyFrame.jpg",
            b"frame",
        ),
        ("DCIM/100APPLE/c.JPG", b"photo"),
        ("PhotoData/Thumbnails/V2/DCIM/100APPLE/a.MOV/5003.JPG", b"s"),
        (
            "PhotoData/Thumbnails/V2/DCIM/100APPLE/a.MOV/5005.JPG",
            b"large",
        ),
        (
            "PhotoData/Thumbnails/V2/DCIM/100APPLE/c.JPG/5005.JPG",
            b"small photo",
        ),
    ]);
    let mut phone = bench.open();
    let files = list(&mut phone).files;

    assert_eq!(files.len(), 4);
    let mut beginning = |index: usize| phone.preview(&files[index], Extent::Beginning);
    for (index, expected) in [(0, "large"), (2, "small photo"), (3, "frame")] {
        let expected = Excerpt::whole(expected.into());
        assert_eq!(beginning(index).unwrap(), expected);
    }
    assert!(matches!(beginning(1), Err(Error::Unreadable(_))));
    assert_eq!(
        phone.preview(&files[2], Extent::Enough).unwrap(),
        Excerpt::whole(b"photo".to_vec())
    );
}

#[test]
fn a_part_of_a_file_is_read_from_where_it_starts() {
    let content: Vec<u8> = (0..=u8::MAX).cycle().take(3_000_000).collect();
    let bench = Bench::trusted(&[("DCIM/100APPLE/a.MOV", &content)]);
    bench.phone.read_at_most(300_000);
    let mut phone = bench.open();
    let file = list(&mut phone).files.remove(0);

    assert_eq!(assemble(&mut phone, &file, 1_100_000), content);
    assert_eq!(bench.phone.opened_files(), 0);
}

#[test]
fn phones_are_noticed_while_they_come_and_go() {
    let bench = Bench::new(&[]);
    let seen = watch(bench.muxer());
    let phones = seen.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(phones.len(), 1);
    assert_eq!(phones[0].name, NAME);
    let udid = UDID.to_owned();
    assert_eq!(phones[0].device, Device::Iphone { udid });

    bench.phone.unplug();
    assert_eq!(sizes(&seen), 0);
    bench.phone.plug_in();
    let again = seen.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(again[0].device, phones[0].device);
    assert_ne!(again[0].address, phones[0].address);
}

#[test]
fn phones_are_noticed_when_usbmuxd_starts_and_ends_with_them() {
    let Bench { phone, home } = Bench::new(&[]);
    drop(phone);
    let socket = home.path().join("usbmuxd");
    let seen = watch(Muxer::at(&socket));
    assert!(seen.recv_timeout(Duration::from_millis(200)).is_err());

    for _ in 0..2 {
        let phone = Emulated::start(&socket, &home.path().join("phone")).unwrap();
        assert_eq!(sizes(&seen), 1);
        drop(phone);
        while sizes(&seen) != 0 {}
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn any_file_arrives_unchanged_in_pieces_of_any_size(
        content in prop::collection::vec(any::<u8>(), 0..300_000),
        most in 1_000_u64..200_000,
    ) {
        let bench = Bench::trusted(&[("DCIM/100APPLE/a.jpg", &content)]);
        bench.phone.read_at_most(most);
        let mut phone = bench.open();
        let files = list(&mut phone).files;
        let on_disk = fs::File::open(bench.storage("DCIM/100APPLE/a.jpg")).unwrap();

        prop_assert_eq!(&whole(&mut phone, &files[0]).unwrap(), &Excerpt::whole(content));
        prop_assert_eq!(
            phone.fingerprint(&files[0]).unwrap(),
            Fingerprint::of_file(&on_disk).unwrap()
        );
    }
}
