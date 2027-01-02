use std::io::Read;

use blikk_core::item::Size;
use image::metadata::Orientation;
use image::{DynamicImage, GrayImage, RgbImage};
use jpeg_decoder::{CodingProcess, Decoder, PixelFormat};

use crate::photo::turned;
use crate::{Error, Result};

pub(crate) struct Header {
    pub(crate) size: Size,
    pub(crate) xmp: Option<Vec<u8>>,
}

pub(crate) fn header(reader: impl Read) -> Result<Header> {
    let mut decoder = Decoder::new(reader);
    decoder.read_info()?;
    let info = decoder.info().ok_or(Error::NoPicture)?;
    let size = Size {
        width: info.width.into(),
        height: info.height.into(),
    };
    Ok(Header {
        size: turned(size, orientation(&decoder)),
        xmp: decoder.xmp_data().map(<[u8]>::to_vec),
    })
}

pub(crate) fn sequential_size(reader: impl Read) -> Option<(u32, u32)> {
    let mut decoder = Decoder::new(reader);
    decoder.read_info().ok()?;
    let header = decoder.info()?;
    (header.coding_process == CodingProcess::DctSequential)
        .then(|| (header.width.into(), header.height.into()))
}

pub(crate) fn load(reader: impl Read, edge: Option<u32>) -> Result<Option<RgbImage>> {
    let mut decoder = Decoder::new(reader);
    decoder.read_info()?;
    let format = decoder.info().ok_or(Error::NoPicture)?.pixel_format;
    if !matches!(format, PixelFormat::L8 | PixelFormat::RGB24) {
        return Ok(None);
    }
    if let Some(edge) = edge.and_then(|edge| u16::try_from(edge).ok()) {
        decoder.scale(edge, edge)?;
    }
    let pixels = decoder.decode()?;
    let info = decoder.info().ok_or(Error::NoPicture)?;
    let (width, height) = (info.width.into(), info.height.into());
    let picture = match format {
        PixelFormat::L8 => GrayImage::from_raw(width, height, pixels).map(DynamicImage::from),
        PixelFormat::RGB24 => RgbImage::from_raw(width, height, pixels).map(DynamicImage::from),
        PixelFormat::L16 | PixelFormat::CMYK32 => None,
    };
    let mut picture = picture.ok_or(Error::NoPicture)?;
    picture.apply_orientation(orientation(&decoder));
    Ok(Some(picture.into_rgb8()))
}

fn orientation<R: Read>(decoder: &Decoder<R>) -> Orientation {
    decoder
        .exif_data()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms)
}
