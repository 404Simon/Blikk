use std::fs::File;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek};
use std::path::Path;

use blikk_core::item::Size;
use exif::{In, Tag};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage};

use crate::{Error, Known, Result, heif, jpeg, motion, raw, time};

enum Format {
    Jpeg,
    Heif,
    Raw,
    Other,
}

const SNIFFED: u64 = 32;
const SHARP_ENOUGH: u32 = 320;
pub(crate) const LARGEST_SHOWN: u32 = 8192;
const BACKGROUND: u8 = 255;

fn start_of(path: &Path) -> io::Result<Vec<u8>> {
    let mut start = Vec::new();
    File::open(path)?.take(SNIFFED).read_to_end(&mut start)?;
    Ok(start)
}

pub(crate) fn is_shown_directly(path: &Path) -> io::Result<bool> {
    let is_decodable = match image::guess_format(&start_of(path)?) {
        Ok(ImageFormat::Jpeg) => jpeg::is_sequential(BufReader::new(File::open(path)?)),
        Ok(ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif | ImageFormat::Bmp) => true,
        _ => false,
    };
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    Ok(is_decodable
        && reader
            .into_dimensions()
            .is_ok_and(|(width, height)| width.max(height) <= LARGEST_SHOWN))
}

fn format(path: &Path) -> Result<Format> {
    let start = start_of(path)?;
    if heif::is_heif(&start) {
        return Ok(Format::Heif);
    }
    if raw::is_raw(path) {
        return Ok(Format::Raw);
    }
    Ok(match image::guess_format(&start) {
        Ok(ImageFormat::Jpeg) => Format::Jpeg,
        _ => Format::Other,
    })
}

pub(crate) fn inspect(path: &Path) -> Result<Known> {
    Ok(match format(path)? {
        Format::Jpeg => {
            let file = File::open(path)?;
            let bytes = file.metadata()?.len();
            let header = jpeg::header(BufReader::new(file))?;
            Known {
                size: header.size,
                taken: time::photographed(&mut BufReader::new(File::open(path)?)),
                milliseconds: None,
                motion: header
                    .xmp
                    .and_then(|xmp| motion::start(&xmp, bytes))
                    .filter(|start| motion::is_video_at(path, *start)),
            }
        }
        Format::Raw => {
            let raw::Preview { mut picture, tags } = raw::preview(path, None)?;
            let size = jpeg::header(&mut picture)?.size;
            picture.rewind()?;
            Known {
                size: turned(size, orientation(tags.as_deref())),
                taken: time::photographed(&mut picture)
                    .or_else(|| time::photographed(&mut Cursor::new(tags?)))
                    .or_else(|| time::photographed(&mut BufReader::new(File::open(path).ok()?))),
                milliseconds: None,
                motion: None,
            }
        }
        Format::Heif => Known {
            size: heif::size(path)?,
            taken: time::photographed(&mut BufReader::new(File::open(path)?)),
            milliseconds: None,
            motion: None,
        },
        Format::Other => {
            let mut decoder = ImageReader::open(path)?
                .with_guessed_format()?
                .into_decoder()?;
            let (width, height) = decoder.dimensions();
            let orientation = decoder.orientation()?;
            Known {
                size: turned(Size { width, height }, orientation),
                taken: time::photographed(&mut BufReader::new(File::open(path)?)),
                milliseconds: None,
                motion: None,
            }
        }
    })
}

pub(crate) fn load(path: &Path, edge: Option<u32>) -> Result<RgbImage> {
    match format(path)? {
        Format::Jpeg => load_jpeg(BufReader::new(File::open(path)?), edge),
        Format::Raw => {
            let raw::Preview { picture, tags } = raw::preview(path, edge)?;
            let mut picture = DynamicImage::from(load_jpeg(picture, edge)?);
            picture.apply_orientation(orientation(tags.as_deref()));
            Ok(picture.into_rgb8())
        }
        Format::Heif => heif::load(path),
        Format::Other => {
            let mut decoder = ImageReader::open(path)?
                .with_guessed_format()?
                .into_decoder()?;
            let orientation = decoder.orientation()?;
            let mut picture = DynamicImage::from_decoder(decoder)?;
            picture.apply_orientation(orientation);
            Ok(flatten(picture))
        }
    }
}

pub(crate) fn embedded(path: &Path) -> Result<RgbImage> {
    let tags = time::tags(&mut BufReader::new(File::open(path)?)).ok_or(Error::NoPicture)?;
    let number = |tag| {
        let value = &tags.get_field(tag, In::THUMBNAIL)?.value;
        usize::try_from(value.get_uint(0)?).ok()
    };
    let picture = number(Tag::JPEGInterchangeFormat)
        .and_then(|start| tags.buf().get(start..))
        .zip(number(Tag::JPEGInterchangeFormatLength))
        .and_then(|(rest, length)| rest.get(..length))
        .ok_or(Error::NoPicture)?;
    let mut picture = DynamicImage::from(if_sharp(load_jpeg(Cursor::new(picture), None)?)?);
    picture.apply_orientation(orientation(Some(tags.buf())));
    Ok(picture.into_rgb8())
}

pub(crate) fn sharp(path: &Path) -> Result<RgbImage> {
    if_sharp(load(path, None)?)
}

fn if_sharp(picture: RgbImage) -> Result<RgbImage> {
    if picture.width().max(picture.height()) < SHARP_ENOUGH {
        return Err(Error::NoPicture);
    }
    Ok(picture)
}

fn orientation(tags: Option<&[u8]>) -> Orientation {
    tags.and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms)
}

fn load_jpeg(mut reader: impl BufRead + Seek, edge: Option<u32>) -> Result<RgbImage> {
    if let Ok(Some(picture)) = jpeg::load(&mut reader, edge) {
        return Ok(picture);
    }
    reader.rewind()?;
    let mut decoder = image::codecs::jpeg::JpegDecoder::new(reader)?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture.into_rgb8())
}

pub(crate) const fn turned(size: Size, orientation: Orientation) -> Size {
    match orientation {
        Orientation::NoTransforms
        | Orientation::Rotate180
        | Orientation::FlipHorizontal
        | Orientation::FlipVertical => size,
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => Size {
            width: size.height,
            height: size.width,
        },
    }
}

pub(crate) fn flatten(picture: DynamicImage) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.into_rgb8();
    }
    let picture = picture.into_rgba8();
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [red, green, blue, alpha] = picture.get_pixel(x, y).0;
        Rgb([red, green, blue].map(|channel| over_background(channel, alpha)))
    })
}

fn over_background(channel: u8, alpha: u8) -> u8 {
    let mixed =
        u16::from(channel) * u16::from(alpha) + u16::from(BACKGROUND) * u16::from(u8::MAX - alpha);
    u8::try_from(mixed / u16::from(u8::MAX)).unwrap_or(u8::MAX)
}
