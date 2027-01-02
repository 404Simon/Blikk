#![expect(
    clippy::disallowed_methods,
    reason = "these tests create their own pictures"
)]

use std::io::Cursor;
use std::path::{Path, PathBuf};

use blikk_core::item::{LocalTime, Size};
use gstreamer::prelude::*;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use jiff::tz::TimeZone;
use proptest::prelude::*;
use tempfile::TempDir;

use crate::{
    convert, cr3, draw_from_beginning, draw_from_smaller, draw_thumbnail, extract_motion, inspect,
    is_shown_directly, raw,
};

const TURNED_LEFT: u8 = 6;

fn picture(width: u32, height: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, _| {
        if x < width / 2 {
            Rgb([220, 20, 20])
        } else {
            Rgb([20, 20, 220])
        }
    })
}

fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    picture(width, height)
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
        .unwrap();
    bytes
}

fn segment(content: &[u8]) -> Vec<u8> {
    let length = u16::try_from(content.len() + 2).unwrap();
    [&[0xff, 0xe1], length.to_be_bytes().as_slice(), content].concat()
}

fn with_segment(jpeg: &[u8], content: &[u8]) -> Vec<u8> {
    [&jpeg[..2], &segment(content), &jpeg[2..]].concat()
}

fn entry(tag: u16, kind: u16, count: u32, value: [u8; 4]) -> Vec<u8> {
    [
        tag.to_le_bytes().as_slice(),
        &kind.to_le_bytes(),
        &count.to_le_bytes(),
        &value,
    ]
    .concat()
}

fn exif(orientation: u8, taken: &str) -> Vec<u8> {
    let taken = format!("{taken}\0");
    let count = u32::try_from(taken.len()).unwrap();
    [
        b"Exif\0\0II*\0\x08\0\0\0\x02\0".as_slice(),
        &entry(0x0112, 3, 1, [orientation, 0, 0, 0]),
        &entry(0x8769, 4, 1, 38_u32.to_le_bytes()),
        &[0; 4],
        &[1, 0],
        &entry(0x9003, 2, count, 56_u32.to_le_bytes()),
        &[0; 4],
        taken.as_bytes(),
    ]
    .concat()
}

fn local(year: i16, month: i8, day: i8, hour: i8) -> LocalTime {
    let taken = jiff::civil::date(year, month, day).at(hour, 0, 0, 0);
    LocalTime(
        taken
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap()
            .timestamp()
            .as_second(),
    )
}

struct Folder(TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn thumbnail(&self, path: &Path) -> RgbImage {
        let target = self.0.path().join("cache/thumbnail.jpg");
        draw_thumbnail(path, &target).unwrap();
        image::open(target).unwrap().into_rgb8()
    }

    fn video(&self, name: &str, format: &str) -> PathBuf {
        self.filmed(name, "pattern=red", format)
    }

    fn filmed(&self, name: &str, picture: &str, format: &str) -> PathBuf {
        gstreamer::init().unwrap();
        let path = self.0.path().join(name);
        let pipeline = gstreamer::parse::launch(&format!(
            "videotestsrc num-buffers=60 {picture} ! video/x-raw,width=320,height=180,framerate=30/1
             ! {format} ! filesink location=\"{}\"",
            path.display()
        ))
        .unwrap();
        pipeline.set_state(gstreamer::State::Playing).unwrap();
        let ended = pipeline.bus().unwrap().timed_pop_filtered(
            gstreamer::ClockTime::from_seconds(20),
            &[gstreamer::MessageType::Eos, gstreamer::MessageType::Error],
        );
        pipeline.set_state(gstreamer::State::Null).unwrap();
        assert_eq!(ended.unwrap().type_(), gstreamer::MessageType::Eos);
        path
    }
}

fn is_close(Rgb(actual): Rgb<u8>, expected: [u8; 3]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) < 25)
}

#[test]
fn a_photo_has_its_capture_date_and_its_upright_size() {
    let folder = Folder::new();
    let bytes = with_segment(&jpeg(80, 40), &exif(TURNED_LEFT, "2024:05:17 13:00:00"));
    let inspection = inspect(&folder.write("a.jpg", &bytes)).unwrap();

    assert_eq!(inspection.taken, local(2024, 5, 17, 13));
    assert_eq!(
        inspection.size,
        Some(Size {
            width: 40,
            height: 80
        })
    );
}

#[test]
fn a_thumbnail_is_small_and_upright() {
    let folder = Folder::new();
    let bytes = with_segment(&jpeg(4000, 2000), &exif(TURNED_LEFT, "2024:05:17 13:00:00"));
    let thumbnail = folder.thumbnail(&folder.write("a.jpg", &bytes));

    assert_eq!(thumbnail.dimensions(), (256, 512));
    assert!(is_close(*thumbnail.get_pixel(128, 20), [220, 20, 20]));
    assert!(is_close(*thumbnail.get_pixel(128, 490), [20, 20, 220]));
}

#[test]
fn a_small_picture_is_not_enlarged() {
    let folder = Folder::new();

    let thumbnail = folder.thumbnail(&folder.write("a.jpg", &jpeg(60, 30)));

    assert_eq!(thumbnail.dimensions(), (60, 30));
}

#[test]
fn a_transparent_picture_gets_a_white_background() {
    let folder = Folder::new();
    let path = folder.0.path().join("a.png");
    DynamicImage::from(RgbaImage::from_pixel(30, 30, Rgba([0, 0, 0, 0])))
        .save(&path)
        .unwrap();

    let thumbnail = folder.thumbnail(&path);

    assert!(is_close(*thumbnail.get_pixel(15, 15), [255, 255, 255]));
}

#[test]
fn a_raw_file_shows_its_embedded_photo() {
    let folder = Folder::new();
    let embedded = with_segment(&jpeg(600, 400), &exif(1, "2023:01:02 03:00:00"));
    let length = u32::try_from(embedded.len()).unwrap();
    let bytes = [
        b"IIU\0\x08\0\0\0\x01\0".as_slice(),
        &entry(0x002e, 7, length, 26_u32.to_le_bytes()),
        &[0; 4],
        &embedded,
    ]
    .concat();
    let path = folder.write("P1.RW2", &bytes);

    let inspection = inspect(&path).unwrap();
    assert_eq!(inspection.taken, local(2023, 1, 2, 3));
    assert_eq!(folder.thumbnail(&path).dimensions(), (512, 341));
}

fn boxed(kind: [u8; 4], content: &[u8]) -> Vec<u8> {
    let length = u32::try_from(content.len() + 8).unwrap();
    [length.to_be_bytes().as_slice(), &kind, content].concat()
}

#[test]
fn a_canon_raw_file_is_shown_upright_with_its_date() {
    let folder = Folder::new();
    let start = boxed(*b"ftyp", b"crx \0\0\0\x01crx isom");
    let picture = jpeg(600, 400);
    let tags = exif(TURNED_LEFT, "2023:01:02 03:00:00");
    let tags = boxed(*b"CMT1", tags.strip_prefix(b"Exif\0\0").unwrap());
    let tags = boxed(*b"uuid", &[cr3::TAGS.as_slice(), &tags].concat());
    let size = u32::try_from(picture.len()).unwrap().to_be_bytes();
    let moov = |at: usize| {
        let at = u64::try_from(at).unwrap().to_be_bytes();
        let sizes = boxed(*b"stsz", &[[0; 4], size, [0, 0, 0, 1]].concat());
        let places = boxed(*b"co64", &[[0, 0, 0, 0, 0, 0, 0, 1], at].concat());
        let table = boxed(*b"stbl", &[sizes, places].concat());
        let track = boxed(*b"trak", &boxed(*b"mdia", &boxed(*b"minf", &table)));
        boxed(*b"moov", &[tags.as_slice(), &track].concat())
    };
    let at = start.len() + moov(0).len() + 8;
    let bytes = [start, moov(at), boxed(*b"mdat", &picture)].concat();
    let path = folder.write("IMG_1.CR3", &bytes);

    let inspection = inspect(&path).unwrap();
    assert_eq!(inspection.taken, local(2023, 1, 2, 3));
    let size = inspection.size.unwrap();
    assert_eq!((size.width, size.height), (400, 600));
    assert_eq!(folder.thumbnail(&path).dimensions(), (341, 512));
}

#[test]
fn a_motion_photo_gives_its_clip_back() {
    let folder = Folder::new();
    let clip = b"\0\0\0\x18ftypmp42 and the rest of the clip";
    let xmp = format!(
        "http://ns.adobe.com/xap/1.0/\0<Container:Item Item:Semantic=\"MotionPhoto\" Item:Length=\"{}\"/>",
        clip.len()
    );
    let photo = with_segment(&jpeg(80, 40), xmp.as_bytes());
    let path = folder.write("a.MP.jpg", &[photo.as_slice(), clip].concat());

    let start = inspect(&path).unwrap().motion.unwrap();
    let target = folder.0.path().join("clip.mp4");
    extract_motion(&path, start, &target).unwrap();

    assert_eq!(std::fs::read(target).unwrap(), clip);
}

fn with_embedded(photo: &[u8], embedded: &[u8]) -> Vec<u8> {
    let length = u32::try_from(embedded.len()).unwrap();
    let tags = [
        b"Exif\0\0II*\0\x08\0\0\0\x01\0".as_slice(),
        &entry(0x0112, 3, 1, [TURNED_LEFT, 0, 0, 0]),
        &26_u32.to_le_bytes(),
        &[2, 0],
        &entry(0x0201, 4, 1, 56_u32.to_le_bytes()),
        &entry(0x0202, 4, 1, length.to_le_bytes()),
        &[0; 4],
        embedded,
    ]
    .concat();
    with_segment(photo, &tags)
}

#[test]
fn the_beginning_of_a_photo_has_a_preview() {
    let folder = Folder::new();
    let photo = with_embedded(&jpeg(4000, 3000), &jpeg(500, 375));
    let path = folder.write("a.jpg", &photo[..20_000]);
    let target = folder.0.path().join("b.jpg");

    draw_from_beginning(&path, &target).unwrap();

    let drawn = image::open(&target).unwrap().into_rgb8();
    assert_eq!(drawn.dimensions(), (375, 500));
    assert!(is_close(*drawn.get_pixel(180, 50), [220, 20, 20]));
    for photo in [
        with_embedded(&jpeg(4000, 3000), &jpeg(160, 120)),
        jpeg(400, 300),
    ] {
        let path = folder.write("c.jpg", &photo);
        assert!(draw_from_beginning(&path, &target).is_err());
    }
}

#[test]
fn a_smaller_picture_is_drawn_only_when_it_is_sharp_enough() {
    let folder = Folder::new();
    let target = folder.0.path().join("b.jpg");
    let sharp = folder.write("a.jpg", &jpeg(480, 360));
    draw_from_smaller(&sharp, &target).unwrap();
    assert_eq!(image::open(&target).unwrap().width(), 480);

    let blurred = folder.write("c.jpg", &jpeg(160, 120));
    assert!(draw_from_smaller(&blurred, &target).is_err());
}

#[test]
fn the_beginning_of_a_video_has_its_first_frame() {
    let folder = Folder::new();
    let film = folder.video("a.mp4", "openh264enc bitrate=20000000 ! h264parse ! mp4mux");
    let mut beginning = std::fs::read(&film).unwrap();
    let index = beginning
        .windows(4)
        .rposition(|name| name == b"moov")
        .unwrap();
    let half = index / 2;
    beginning[half..index - 4].fill(0);
    let path = folder.write("b.mp4", &beginning);
    let target = folder.0.path().join("b.jpg");

    draw_from_beginning(&path, &target).unwrap();

    let drawn = image::open(&target).unwrap().into_rgb8();
    assert!(is_close(*drawn.get_pixel(160, 90), [255, 0, 0]));
}

#[test]
fn a_video_has_a_length_a_size_and_a_poster() {
    let folder = Folder::new();
    for (name, format) in [
        ("a.mov", "jpegenc ! qtmux"),
        ("a.mkv", "jpegenc ! matroskamux"),
        ("a.avi", "jpegenc ! avimux"),
        ("a.mp4", "openh264enc ! h264parse ! mp4mux"),
    ] {
        let path = folder.video(name, format);
        let inspection = inspect(&path).unwrap();

        assert_eq!(
            inspection.size,
            Some(Size {
                width: 320,
                height: 180
            })
        );
        let milliseconds = inspection.milliseconds.unwrap();
        assert!((1_900..=2_100).contains(&milliseconds), "{name}");
        assert!(is_close(
            *folder.thumbnail(&path).get_pixel(160, 90),
            [255, 0, 0]
        ));
    }
}

#[test]
fn a_video_filmed_upright_is_shown_upright() {
    let folder = Folder::new();
    for (turn, width, height) in [
        (0, 320, 180),
        (90, 180, 320),
        (180, 320, 180),
        (270, 180, 320),
    ] {
        let format = format!("jpegenc ! taginject tags=image-orientation=rotate-{turn} ! qtmux");
        let path = folder.video("a.mov", &format);

        let size = Some(Size { width, height });
        assert_eq!(inspect(&path).unwrap().size, size, "{turn}");
        let drawn = folder.thumbnail(&path);
        assert_eq!(drawn.height() > drawn.width(), height > width, "{turn}");
    }
}

#[test]
fn a_bright_video_keeps_its_colours() {
    let folder = Folder::new();
    for (colorimetry, filmed, shown) in [
        ("bt709", 0xffc8_3c3c_u32, [200, 60, 60]),
        ("bt2100-hlg", 0xff93_4f42, [189, 79, 76]),
        ("bt2100-hlg", 0xff6f_9951, [93, 176, 83]),
        ("bt2100-pq", 0xff7b_564e, [200, 60, 60]),
        ("bt2100-pq", 0xff53_4c82, [60, 60, 200]),
    ] {
        let path = folder.filmed(
            "a.mov",
            &format!("pattern=solid-color foreground-color={filmed}"),
            &format!("videoconvert ! video/x-raw,format=I420,colorimetry={colorimetry} ! openh264enc bitrate=2000000 ! h264parse ! qtmux"),
        );
        let drawn = *folder.thumbnail(&path).get_pixel(160, 90);
        assert!(
            is_close(drawn, shown),
            "{colorimetry}: {drawn:?} instead of {shown:?}"
        );
    }
}

#[test]
fn a_video_without_a_decoder_says_so() {
    let folder = Folder::new();
    let path = folder.video("a.mov", "jpegenc ! qtmux");
    let mut film = std::fs::read(&path).unwrap();
    let codec = film.windows(4).rposition(|bytes| bytes == b"jpeg").unwrap();
    film[codec..codec + 4].copy_from_slice(b"zzzz");
    let path = folder.write("b.mov", &film);

    let drawn = draw_thumbnail(&path, &folder.0.path().join("b.jpg"));
    assert!(
        matches!(drawn, Err(crate::Error::MissingCodec)),
        "{drawn:?}"
    );
    let inspection = inspect(&path).unwrap();
    assert!(inspection.fingerprint.is_some() && inspection.size.is_none());
}

#[test]
fn a_video_is_dated_by_when_it_was_filmed() {
    const SECONDS_FROM_1904_TO_1970: u32 = 2_082_844_800;
    let folder = Folder::new();
    let path = folder.video("a.mov", "jpegenc ! qtmux");
    let filmed: u32 = 1_715_918_400;
    let mut bytes = std::fs::read(&path).unwrap();
    let header = bytes.windows(4).position(|name| name == b"mvhd").unwrap();
    bytes[header + 8..header + 12]
        .copy_from_slice(&(filmed + SECONDS_FROM_1904_TO_1970).to_be_bytes());
    std::fs::write(&path, bytes).unwrap();

    let here = jiff::Timestamp::from_second(filmed.into())
        .unwrap()
        .to_zoned_datetime(TimeZone::system());
    assert_eq!(
        inspect(&path).unwrap().taken,
        LocalTime(i64::from(filmed) + i64::from(here.offset().seconds()))
    );
}

#[test]
fn a_photo_that_was_cut_off_shows_what_is_left() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("half.jpg");
    let whole = with_segment(&jpeg(1600, 1200), &exif(1, "2024:05:17 13:00:00"));
    std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();

    assert_eq!(inspect(&path).unwrap().taken, local(2024, 5, 17, 13));
    let target = folder.path().join("thumbnail.jpg");
    draw_thumbnail(&path, &target).unwrap();
    let top = *image::open(target).unwrap().to_rgb8().get_pixel(10, 10);
    assert!(is_close(top, [220, 20, 20]), "{top:?}");
}

#[test]
fn a_broken_file_has_no_size_and_no_thumbnail() {
    let folder = Folder::new();
    for name in ["a.jpg", "a.png", "a.heic", "a.rw2", "a.mp4"] {
        let path = folder.write(name, b"not a picture");
        assert_eq!(inspect(&path).unwrap().size, None);
        assert!(draw_thumbnail(&path, &folder.0.path().join("thumbnail.jpg")).is_err());
    }
}

proptest! {
    #[test]
    fn any_bytes_are_safe_to_read_as_a_raw_file(
        start in prop::sample::select(vec![b"II*\0\x08\0\0\0".to_vec(), b"MM\0*\0\0\0\x08".to_vec(), b"FUJIFILMCCD-RAW".to_vec(), b"\0\0\0\x0cftypcrx ".to_vec()]),
        rest in prop::collection::vec(any::<u8>(), 0..400),
    ) {
        let folder = Folder::new();
        let path = folder.write("a.rw2", &[start, rest].concat());
        drop(raw::preview(&path, None));
    }
}

#[test]
fn a_progressive_photo_is_converted_before_it_is_shown() {
    let folder = Folder::new();
    let plain = jpeg(600, 400);
    let frame = plain.windows(2).position(|bytes| bytes == [0xff, 0xc0]);
    let mut progressive = plain.clone();
    progressive[frame.unwrap() + 1] = 0xc2;

    assert!(is_shown_directly(&folder.write("a.jpg", &plain)).unwrap());
    assert!(!is_shown_directly(&folder.write("b.jpg", &progressive)).unwrap());
}

#[test]
fn a_photo_with_an_empty_table_is_converted() {
    let folder = Folder::new();
    let plain = jpeg(600, 400);
    let photo = [&plain[..2], &[0xff, 0xc4, 0, 2], &plain[2..]].concat();
    let target = folder.write("target.jpg", &[]);

    convert(&folder.write("a.jpg", &photo), &target).unwrap();

    assert_eq!(image::image_dimensions(&target).unwrap(), (600, 400));
}

#[test]
fn a_panorama_is_shown_smaller() {
    let folder = Folder::new();
    for (name, format) in [("a.jpg", ImageFormat::Jpeg), ("a.png", ImageFormat::Png)] {
        let mut bytes = Cursor::new(Vec::new());
        picture(12_000, 750).write_to(&mut bytes, format).unwrap();
        let panorama = folder.write(name, bytes.get_ref());
        let target = folder.write("target.jpg", &[]);

        assert!(!is_shown_directly(&panorama).unwrap());
        convert(&panorama, &target).unwrap();

        assert_eq!(image::image_dimensions(&target).unwrap(), (8192, 512));
        assert!(is_shown_directly(&target).unwrap());
    }
}
