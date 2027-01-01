use std::fs::File;
use std::ops::Range;
use std::os::unix::fs::FileExt;

use crate::raw::{Embedded, span};

pub(crate) const TAGS: [u8; 16] =
    *b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
const PREVIEW: [u8; 16] = *b"\xea\xf4\x2b\x5e\x1c\x98\x4b\x88\xb9\xfb\xb7\xdc\x40\x6e\x4d\x16";
const IDENTIFIER: u64 = 16;
const MOST_BOXES: usize = 256;

pub(crate) fn is_cr3(start: &[u8]) -> bool {
    start.get(4..12) == Some(b"ftypcrx ")
}

pub(crate) fn embedded(file: &File) -> Embedded {
    let mut embedded = Embedded::default();
    let Ok(metadata) = file.metadata() else {
        return embedded;
    };
    let mut boxes = Boxes {
        file,
        left: MOST_BOXES,
    };
    boxes.walk(0..metadata.len(), &mut embedded);
    embedded
}

struct Boxes<'a> {
    file: &'a File,
    left: usize,
}

impl Boxes<'_> {
    fn array<const N: usize>(&self, at: u64) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        self.file.read_exact_at(&mut bytes, at).ok()?;
        Some(bytes)
    }

    fn long(&self, at: u64) -> Option<u64> {
        self.array(at).map(|bytes| u32::from_be_bytes(bytes).into())
    }

    fn next(&self, range: &Range<u64>) -> Option<([u8; 4], Range<u64>)> {
        let start = range.start;
        let kind = self.array(start.checked_add(4)?)?;
        let (header, length) = match self.long(start)? {
            0 => (8, range.end.checked_sub(start)?),
            1 => (16, u64::from_be_bytes(self.array(start.checked_add(8)?)?)),
            length => (8, length),
        };
        let content = start.checked_add(header)?..start.checked_add(length)?;
        (content.start <= content.end && content.end <= range.end).then_some((kind, content))
    }

    fn walk(&mut self, mut range: Range<u64>, embedded: &mut Embedded) {
        let mut sample = (None, None);
        while range.start < range.end && self.left > 0 {
            self.left -= 1;
            let Some((kind, content)) = self.next(&range) else {
                break;
            };
            range.start = content.end;
            let at = content.start;
            match &kind {
                b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => self.walk(content, embedded),
                b"uuid" => {
                    let inside = at.saturating_add(IDENTIFIER);
                    match self.array(at) {
                        Some(TAGS) => self.walk(inside..content.end, embedded),
                        Some(PREVIEW) => self.walk(inside.saturating_add(8)..content.end, embedded),
                        _ => {}
                    }
                }
                b"CMT1" => embedded.tags = Some(content),
                b"PRVW" => {
                    let length = self.long(at.saturating_add(12));
                    embedded
                        .pictures
                        .extend(span(Some(at.saturating_add(16)), length));
                }
                b"stsz" => sample.1 = self.long(at.saturating_add(4)),
                b"co64" => {
                    let first = self.array(at.saturating_add(8));
                    sample.0 = first.map(u64::from_be_bytes);
                }
                _ => {}
            }
        }
        embedded.pictures.extend(span(sample.0, sample.1));
    }
}
