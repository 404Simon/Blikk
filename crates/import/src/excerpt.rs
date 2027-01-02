use std::os::unix::fs::FileExt;
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::source::{Error, Result, size};

pub(crate) const FIRST_PICTURE: u64 = 6 * 1024 * 1024;
pub(crate) const FIRST_SECONDS: u64 = 16 * 1024 * 1024;
const LARGEST_INDEX: u64 = 64 * 1024 * 1024;
const MOST_BOXES: usize = 16;
const HEADER: u64 = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt {
    bytes: u64,
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Part {
    at: u64,
    #[serde(with = "serde_bytes")]
    content: Vec<u8>,
}

impl Excerpt {
    pub(crate) fn whole(content: Vec<u8>) -> Self {
        Self {
            bytes: size(&content),
            parts: vec![Part { at: 0, content }],
        }
    }

    pub(crate) fn part(bytes: u64, at: u64, content: Vec<u8>) -> Self {
        Self {
            bytes,
            parts: vec![Part { at, content }],
        }
    }

    pub(crate) fn of_video(
        bytes: u64,
        beginning: u64,
        mut read: impl FnMut(u64, u64) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        let mut take = |at, length| read(at, length).map(|content| Part { at, content });
        let mut parts = vec![take(0, bytes.min(beginning))?];
        let mut at = 0;
        for _ in 0..MOST_BOXES {
            let header = take(at, HEADER.min(bytes - at))?;
            let Some((kind, length)) = measure(&header.content, bytes - at) else {
                break;
            };
            let Some(end) = at.checked_add(length).filter(|end| *end <= bytes) else {
                break;
            };
            parts.push(header);
            if kind == *b"moov" {
                if end > beginning {
                    if length > LARGEST_INDEX {
                        return Err(Error::Unreadable("its index is too large".to_owned()));
                    }
                    parts.push(take(at, length)?);
                }
                break;
            }
            at = end;
        }
        Ok(Self { bytes, parts })
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the file is a temporary one outside of every library"
    )]
    pub fn write_to(&self, file: &fs::File) -> io::Result<()> {
        file.set_len(self.bytes)?;
        for Part { at, content } in &self.parts {
            file.write_all_at(content, *at)?;
        }
        Ok(())
    }
}

fn measure(header: &[u8], left: u64) -> Option<([u8; 4], u64)> {
    let (short, rest) = header.split_first_chunk()?;
    let (kind, rest) = rest.split_first_chunk()?;
    let (length, smallest) = match u32::from_be_bytes(*short) {
        0 => (left, 8),
        1 => (u64::from_be_bytes(*rest.first_chunk()?), HEADER),
        length => (length.into(), 8),
    };
    (length >= smallest).then_some((*kind, length))
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use proptest::prelude::*;

    use super::*;

    const LARGE: usize = 40 * 1024 * 1024;

    fn part(kind: [u8; 4], content: &[u8]) -> Vec<u8> {
        let length = u32::try_from(content.len() + 8).unwrap();
        [&length.to_be_bytes(), kind.as_slice(), content].concat()
    }

    fn shorten(film: &[u8]) -> (Vec<u8>, u64) {
        let mut taken = 0;
        let excerpt = Excerpt::of_video(size(film), FIRST_SECONDS, |at, length| {
            taken += length;
            let at = usize::try_from(at).unwrap();
            Ok(film[at..at + usize::try_from(length).unwrap()].to_vec())
        });
        let mut shortened = tempfile::tempfile().unwrap();
        excerpt.unwrap().write_to(&shortened).unwrap();
        let mut content = Vec::new();
        shortened.read_to_end(&mut content).unwrap();
        (content, taken)
    }

    #[test]
    fn the_index_at_the_end_of_a_large_video_is_found() {
        let start = part(*b"ftyp", b"isom");
        let frames = part(*b"mdat", &vec![7; LARGE]);
        let index = part(*b"moov", b"where the frames are");
        let film = [start, frames, index.clone()].concat();

        let (content, taken) = shorten(&film);

        assert_eq!(content.len(), film.len());
        assert!(content.ends_with(&index));
        assert_eq!(content[..1024 * 1024], film[..1024 * 1024]);
        assert!(taken < size(&film) / 2);
    }

    #[test]
    fn a_video_of_more_than_four_gigabytes_has_a_long_header() {
        let frames = [
            1_u32.to_be_bytes().as_slice(),
            b"mdat",
            &(size(&[0; 16]) + 32 * 1024 * 1024).to_be_bytes(),
            &vec![7; 32 * 1024 * 1024],
        ]
        .concat();
        let index = part(*b"moov", b"where the frames are");
        let film = [frames, index.clone()].concat();

        assert!(shorten(&film).0.ends_with(&index));
    }

    #[test]
    fn an_index_that_lasts_until_the_end_is_found() {
        let frames = part(*b"mdat", &vec![7; LARGE]);
        let index = [&[0; 4], b"moov".as_slice(), b"where the frames are"].concat();
        let film = [frames, index.clone()].concat();

        assert!(shorten(&film).0.ends_with(&index));
    }

    #[test]
    fn a_long_header_is_at_least_as_long_as_itself() {
        let header =
            |length: u64| [&[0, 0, 0, 1], b"mdat".as_slice(), &length.to_be_bytes()].concat();

        assert_eq!(measure(&header(15), 100), None);
        assert_eq!(measure(&header(16), 100), Some((*b"mdat", 16)));
    }

    proptest! {
        #[test]
        fn a_small_video_is_taken_as_it_is(film in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert_eq!(shorten(&film).0, film);
        }
    }
}
