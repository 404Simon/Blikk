mod cr3;
mod hdr;
mod heif;
mod jpeg;
mod motion;
mod photo;
mod raw;
mod time;
mod video;

#[cfg(test)]
mod tests;

use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::item::{Inspection, LocalTime, Size};
use image::RgbImage;
use image::codecs::jpeg::JpegEncoder;

pub use time::local_time;

const THUMBNAIL_EDGE: u32 = 512;
const THUMBNAIL_QUALITY: u8 = 82;
const DISPLAY_QUALITY: u8 = 93;
const VIDEOS: [&str; 10] = [
    "3gp", "avi", "m2ts", "m4v", "mkv", "mov", "mp4", "mpg", "mts", "webm",
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Image(#[from] image::ImageError),
    #[error(transparent)]
    Jpeg(#[from] jpeg_decoder::Error),
    #[error(transparent)]
    Heif(#[from] libheif_rs::HeifError),
    #[error("{0}")]
    Video(String),
    #[error("a plug-in for this video is not installed")]
    MissingCodec,
    #[error("the file has no picture that Blikk can show")]
    NoPicture,
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn inspect(path: &Path) -> io::Result<Inspection> {
    let modified = time::modified(&fs::metadata(path)?)?;
    let fingerprint = Some(Fingerprint::of_file(&File::open(path)?)?);
    Ok(read(path).map_or(
        Inspection {
            taken: modified,
            size: None,
            milliseconds: None,
            motion: None,
            fingerprint,
        },
        |known| Inspection {
            taken: known.taken.unwrap_or(modified),
            size: Some(known.size),
            milliseconds: known.milliseconds,
            motion: known.motion,
            fingerprint,
        },
    ))
}

struct Known {
    taken: Option<LocalTime>,
    size: Size,
    milliseconds: Option<u32>,
    motion: Option<u64>,
}

fn read(path: &Path) -> Result<Known> {
    if is_video(path) {
        video::inspect(path)
    } else {
        photo::inspect(path)
    }
}

pub fn draw_thumbnail(path: &Path, target: &Path) -> Result<()> {
    let picture = if is_video(path) {
        video::poster(path)?
    } else {
        photo::load(path, Some(THUMBNAIL_EDGE))?
    };
    save_thumbnail(&picture, target)
}

pub fn draw_from_beginning(path: &Path, target: &Path) -> Result<()> {
    let picture = if is_video(path) {
        video::first_frame(path)?
    } else {
        photo::embedded(path)?
    };
    save_thumbnail(&picture, target)
}

pub fn draw_from_smaller(path: &Path, target: &Path) -> Result<()> {
    save_thumbnail(&photo::sharp(path)?, target)
}

fn save_thumbnail(picture: &RgbImage, target: &Path) -> Result<()> {
    let thumbnail = shrink(picture, THUMBNAIL_EDGE);
    save(&thumbnail, THUMBNAIL_QUALITY, target)
}

fn shrink(picture: &RgbImage, edge: u32) -> RgbImage {
    let Size { width, height } = fit(picture, edge);
    image::imageops::thumbnail(picture, width, height)
}

pub fn is_shown_directly(path: &Path) -> io::Result<bool> {
    photo::is_shown_directly(path)
}

pub fn convert(path: &Path, target: &Path) -> Result<()> {
    let mut picture = photo::load(path, Some(photo::LARGEST_SHOWN))?;
    if picture.width().max(picture.height()) > photo::LARGEST_SHOWN {
        picture = shrink(&picture, photo::LARGEST_SHOWN);
    }
    save(&picture, DISPLAY_QUALITY, target)
}

pub fn extract_motion(path: &Path, start: u64, target: &Path) -> Result<()> {
    let mut source = File::open(path)?;
    source.seek(SeekFrom::Start(start))?;
    replace(target, |file| {
        io::copy(&mut source, file)?;
        Ok(())
    })
}

fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| VIDEOS.contains(&extension.to_ascii_lowercase().as_str()))
}

fn fit(picture: &RgbImage, edge: u32) -> Size {
    let (width, height) = picture.dimensions();
    let longest = width.max(height).max(1);
    if longest <= edge {
        return Size { width, height };
    }
    let scale = |side: u32| {
        let scaled = u64::from(side) * u64::from(edge) / u64::from(longest);
        u32::try_from(scaled).unwrap_or(edge).max(1)
    };
    Size {
        width: scale(width),
        height: scale(height),
    }
}

fn save(picture: &RgbImage, quality: u8, target: &Path) -> Result<()> {
    replace(target, |file| {
        Ok(JpegEncoder::new_with_quality(file, quality).encode_image(picture)?)
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "this writes to the cache, never to a library"
)]
fn replace(target: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<()>) -> Result<()> {
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut unfinished = target.as_os_str().to_owned();
    unfinished.push(".part");
    let unfinished = PathBuf::from(unfinished);
    let mut file = BufWriter::new(File::create(&unfinished)?);
    write(&mut file)?;
    file.into_inner().map_err(io::IntoInnerError::into_error)?;
    fs::rename(unfinished, target)?;
    Ok(())
}
