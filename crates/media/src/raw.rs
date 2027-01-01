use std::collections::HashSet;
use std::fs;
use std::ops::Range;
use std::path::Path;

use crate::{Error, Result, jpeg};

const EXTENSIONS: [&str; 10] = [
    "arw", "cr2", "dng", "nef", "orf", "pef", "raf", "rw2", "rwl", "srw",
];
const FUJIFILM: &[u8] = b"FUJIFILMCCD-RAW";
const MOST_FOLDERS: usize = 64;

const STRIP_OFFSETS: u16 = 0x0111;
const STRIP_BYTES: u16 = 0x0117;
const SUB_FOLDERS: u16 = 0x014a;
const JPEG_OFFSET: u16 = 0x0201;
const JPEG_BYTES: u16 = 0x0202;
const PANASONIC_JPEG: u16 = 0x002e;

pub(crate) fn is_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
}

pub(crate) fn preview(path: &Path) -> Result<Vec<u8>> {
    let bytes = fs::read(path)?;
    largest_jpeg(&bytes)
        .map(<[u8]>::to_vec)
        .ok_or(Error::NoPicture)
}

pub(crate) fn largest_jpeg(bytes: &[u8]) -> Option<&[u8]> {
    embedded(bytes)
        .into_iter()
        .filter_map(|range| bytes.get(range))
        .filter(|jpeg| jpeg.starts_with(&[0xff, 0xd8]))
        .filter_map(|jpeg| {
            let size = jpeg::dimensions(jpeg)?;
            Some((u64::from(size.width) * u64::from(size.height), jpeg))
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, jpeg)| jpeg)
}

fn embedded(bytes: &[u8]) -> Vec<Range<usize>> {
    if bytes.starts_with(FUJIFILM) {
        let fuji = Tiff {
            bytes,
            is_little: false,
        };
        return span(fuji.long(84), fuji.long(88)).into_iter().collect();
    }
    let tiff = Tiff {
        bytes,
        is_little: bytes.starts_with(b"II"),
    };
    let mut ranges = Vec::new();
    let mut visited = HashSet::new();
    let mut folders: Vec<_> = tiff.long(4).into_iter().collect();
    while let Some(folder) = folders.pop() {
        if folder == 0 || visited.len() >= MOST_FOLDERS || !visited.insert(folder) {
            continue;
        }
        tiff.folder(folder, &mut folders, &mut ranges);
    }
    ranges
}

fn span(start: Option<usize>, length: Option<usize>) -> Option<Range<usize>> {
    let start = start?;
    Some(start..start.checked_add(length?)?)
}

struct Tiff<'a> {
    bytes: &'a [u8],
    is_little: bool,
}

impl Tiff<'_> {
    fn array<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.bytes.get(at..)?.first_chunk().copied()
    }

    fn short(&self, at: usize) -> Option<u16> {
        let bytes = self.array(at)?;
        Some(if self.is_little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn long(&self, at: usize) -> Option<usize> {
        let bytes = self.array(at)?;
        let value = if self.is_little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        };
        usize::try_from(value).ok()
    }

    fn folder(&self, at: usize, folders: &mut Vec<usize>, ranges: &mut Vec<Range<usize>>) {
        let Some(entries) = self.short(at).map(usize::from) else {
            return;
        };
        let mut strip = (None, None);
        let mut jpeg = (None, None);
        let first = at.saturating_add(2);
        for entry in (first..).step_by(12).take(entries) {
            let Some(tag) = self.short(entry) else {
                return;
            };
            let count = self.long(entry.saturating_add(4));
            let value_at = entry.saturating_add(8);
            let value = self.long(value_at);
            match tag {
                STRIP_OFFSETS if count == Some(1) => strip.0 = value,
                STRIP_BYTES if count == Some(1) => strip.1 = value,
                JPEG_OFFSET => jpeg.0 = value,
                JPEG_BYTES => jpeg.1 = value,
                PANASONIC_JPEG => ranges.extend(span(value, count)),
                SUB_FOLDERS if count == Some(1) => folders.extend(value),
                SUB_FOLDERS => {
                    let list = value.unwrap_or_default();
                    let list = (list..).step_by(4).take(count.unwrap_or_default());
                    folders.extend(list.take(MOST_FOLDERS).filter_map(|at| self.long(at)));
                }
                _ => {}
            }
        }
        ranges.extend(span(strip.0, strip.1));
        ranges.extend(span(jpeg.0, jpeg.1));
        let next = entries.saturating_mul(12).saturating_add(first);
        folders.extend(self.long(next));
    }
}
