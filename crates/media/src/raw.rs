use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::os::unix::fs::FileExt;
use std::path::Path;

use blikk_core::item::Size;

use crate::{Error, Result, cr3, jpeg};

const EXTENSIONS: [&str; 11] = [
    "arw", "cr2", "cr3", "dng", "nef", "orf", "pef", "raf", "rw2", "rwl", "srw",
];
const FUJIFILM: &[u8; 15] = b"FUJIFILMCCD-RAW";
const MOST_FOLDERS: usize = 64;
const MOST_TAGS: u64 = 1024 * 1024;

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

#[derive(Default)]
pub(crate) struct Embedded {
    pub(crate) pictures: Vec<Range<u64>>,
    pub(crate) tags: Option<Range<u64>>,
}

pub(crate) struct Preview {
    pub(crate) picture: BufReader<Section>,
    pub(crate) tags: Option<Vec<u8>>,
}

pub(crate) fn preview(path: &Path, edge: Option<u32>) -> Result<Preview> {
    let file = File::open(path)?;
    let Embedded { pictures, tags } = embedded(&file);
    let mut previews = sizes(&file, pictures);
    previews.sort_by_key(|(size, _)| u64::from(size.width) * u64::from(size.height));
    let is_enough = |size: &Size| edge.is_some_and(|edge| size.width.max(size.height) >= edge);
    let smallest = previews.iter().find(|(size, _)| is_enough(size));
    let (_, range) = smallest
        .or_else(|| previews.last())
        .ok_or(Error::NoPicture)?;
    let tags = tags.map(|tags| {
        let mut bytes = Vec::new();
        let section = Section::new(file.try_clone()?, tags);
        section.take(MOST_TAGS).read_to_end(&mut bytes)?;
        io::Result::Ok(bytes)
    });
    Ok(Preview {
        picture: BufReader::new(Section::new(file, range.clone())),
        tags: tags.transpose()?,
    })
}

fn sizes(file: &File, pictures: Vec<Range<u64>>) -> Vec<(Size, Range<u64>)> {
    pictures
        .into_iter()
        .filter_map(|range| {
            let section = Section::new(file.try_clone().ok()?, range.clone());
            let header = jpeg::header(BufReader::new(section)).ok()?;
            Some((header.size, range))
        })
        .collect()
}

pub(crate) struct Section {
    file: File,
    range: Range<u64>,
    position: u64,
}

impl Section {
    const fn new(file: File, range: Range<u64>) -> Self {
        Self {
            file,
            range,
            position: 0,
        }
    }
}

impl Read for Section {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let at = self.range.start.saturating_add(self.position);
        let left = usize::try_from(self.range.end.saturating_sub(at)).unwrap_or(usize::MAX);
        let length = left.min(buffer.len());
        let read = self
            .file
            .read_at(buffer.get_mut(..length).unwrap_or_default(), at)?;
        self.position = self
            .position
            .saturating_add(u64::try_from(read).map_err(io::Error::other)?);
        Ok(read)
    }
}

impl Seek for Section {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let length = self.range.end.saturating_sub(self.range.start);
        let position = match target {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

fn embedded(file: &File) -> Embedded {
    let mut start = [0; FUJIFILM.len()];
    if file.read_exact_at(&mut start, 0).is_err() {
        return Embedded::default();
    }
    if cr3::is_cr3(&start) {
        return cr3::embedded(file);
    }
    Embedded {
        pictures: pictures(file, start),
        tags: None,
    }
}

fn pictures(file: &File, start: [u8; FUJIFILM.len()]) -> Vec<Range<u64>> {
    if start == *FUJIFILM {
        let fuji = Tiff {
            file,
            is_little: false,
        };
        return span(fuji.long(84), fuji.long(88)).into_iter().collect();
    }
    let tiff = Tiff {
        file,
        is_little: start.starts_with(b"II"),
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

pub(crate) fn span(start: Option<u64>, length: Option<u64>) -> Option<Range<u64>> {
    let start = start?;
    Some(start..start.checked_add(length?)?)
}

struct Tiff<'a> {
    file: &'a File,
    is_little: bool,
}

impl Tiff<'_> {
    fn array<const N: usize>(&self, at: u64) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        self.file.read_exact_at(&mut bytes, at).ok()?;
        Some(bytes)
    }

    fn short(&self, at: u64) -> Option<u16> {
        let bytes = self.array(at)?;
        Some(if self.is_little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn long(&self, at: u64) -> Option<u64> {
        let bytes = self.array(at)?;
        let value = if self.is_little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        };
        Some(value.into())
    }

    fn folder(&self, at: u64, folders: &mut Vec<u64>, ranges: &mut Vec<Range<u64>>) {
        let Some(entries) = self.short(at) else {
            return;
        };
        let mut strip = (None, None);
        let mut jpeg = (None, None);
        let first = at.saturating_add(2);
        for entry in (first..).step_by(12).take(entries.into()) {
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
                    let end = list.saturating_add(count.unwrap_or_default().saturating_mul(4));
                    let list = (list..end).step_by(4).take(MOST_FOLDERS);
                    folders.extend(list.filter_map(|at| self.long(at)));
                }
                _ => {}
            }
        }
        ranges.extend(span(strip.0, strip.1));
        ranges.extend(span(jpeg.0, jpeg.1));
        let next = u64::from(entries).saturating_mul(12).saturating_add(first);
        folders.extend(self.long(next));
    }
}
