use std::fs::File;
use std::path::Path;

use blikk_core::item::Size;
use image::RgbImage;
use libheif_rs::{ColorSpace, HeifContext, ImageHandle, LibHeif, RgbChroma, StreamReader};

use crate::{Error, Result};

const BRANDS: [&[u8]; 10] = [
    b"avif", b"avis", b"heic", b"heim", b"heis", b"heix", b"hevc", b"hevx", b"mif1", b"msf1",
];
const RGB: usize = 3;

pub(crate) fn is_heif(start: &[u8]) -> bool {
    start.get(4..8) == Some(b"ftyp")
        && start
            .get(8..12)
            .is_some_and(|brand| BRANDS.contains(&brand))
}

pub(crate) fn size(path: &Path) -> Result<Size> {
    with_picture(path, |handle| {
        Ok(Size {
            width: handle.width(),
            height: handle.height(),
        })
    })
}

pub(crate) fn load(path: &Path) -> Result<RgbImage> {
    with_picture(path, |handle| {
        let picture = LibHeif::new().decode(handle, ColorSpace::Rgb(RgbChroma::Rgb), None)?;
        let plane = picture.planes().interleaved.ok_or(Error::NoPicture)?;
        let (Ok(width), Ok(height)) = (usize::try_from(plane.width), usize::try_from(plane.height))
        else {
            return Err(Error::NoPicture);
        };
        let mut pixels = Vec::with_capacity(width * height * RGB);
        for line in plane.data.chunks(plane.stride).take(height) {
            pixels.extend(line.get(..width * RGB).ok_or(Error::NoPicture)?);
        }
        RgbImage::from_raw(plane.width, plane.height, pixels).ok_or(Error::NoPicture)
    })
}

fn with_picture<T>(path: &Path, read: impl FnOnce(&ImageHandle) -> Result<T>) -> Result<T> {
    let file = File::open(path)?;
    let bytes = file.metadata()?.len();
    let context = HeifContext::read_from_reader(Box::new(StreamReader::new(file, bytes)))?;
    read(&context.primary_image_handle()?)
}
