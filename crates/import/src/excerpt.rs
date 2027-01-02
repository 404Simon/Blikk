use std::os::unix::fs::FileExt;
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::film;
use crate::source::{Error, Result, size};

const FIRST_PICTURE: u64 = 6 * 1024 * 1024;
const LARGEST_FRAME: u64 = 16 * 1024 * 1024;
const FIRST_SECONDS: u64 = 16 * 1024 * 1024;
const LARGEST_INDEX: u64 = 64 * 1024 * 1024;
const MOST_BOXES: usize = 16;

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

    pub(crate) fn of_first_frame(
        bytes: u64,
        mut read: impl FnMut(u64, u64) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        let mut parts = find_index(bytes, &mut read)?;
        let index = parts.last().map(|index| index.content.as_slice());
        let frame = index
            .and_then(film::first_frame)
            .filter(|(_, length)| *length <= LARGEST_FRAME)
            .filter(|(at, length)| at.checked_add(*length).is_some_and(|end| end <= bytes));
        let (at, length) = frame.unwrap_or_else(|| (0, bytes.min(FIRST_PICTURE)));
        parts.push(take(&mut read, at, length)?);
        Ok(Self { bytes, parts })
    }

    pub(crate) fn of_first_seconds(
        bytes: u64,
        mut read: impl FnMut(u64, u64) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        let mut parts = find_index(bytes, &mut read)?;
        parts.push(take(&mut read, 0, bytes.min(FIRST_SECONDS))?);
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

fn take(read: &mut impl FnMut(u64, u64) -> Result<Vec<u8>>, at: u64, length: u64) -> Result<Part> {
    read(at, length).map(|content| Part { at, content })
}

fn find_index(bytes: u64, read: &mut impl FnMut(u64, u64) -> Result<Vec<u8>>) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    let mut at = 0;
    for _ in 0..MOST_BOXES {
        let header = take(read, at, film::HEADER.min(bytes - at))?;
        let Some((kind, length)) = film::measure(&header.content, bytes - at) else {
            break;
        };
        let Some(end) = at.checked_add(length).filter(|end| *end <= bytes) else {
            break;
        };
        parts.push(header);
        if kind == *b"moov" {
            if length > LARGEST_INDEX {
                return Err(Error::Unreadable("its index is too large".to_owned()));
            }
            parts.push(take(read, at, length)?);
            break;
        }
        at = end;
    }
    Ok(parts)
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

    type Reading<'a> = &'a mut dyn FnMut(u64, u64) -> Result<Vec<u8>>;

    fn shorten(film: &[u8]) -> (Vec<u8>, u64) {
        shorten_with(film, |bytes, read| Excerpt::of_first_seconds(bytes, read))
    }

    fn shorten_with(
        film: &[u8],
        make: impl FnOnce(u64, Reading<'_>) -> Result<Excerpt>,
    ) -> (Vec<u8>, u64) {
        let mut taken = 0;
        let excerpt = make(size(film), &mut |at, length| {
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

    fn index(track: &[u8], sizes: &[u8], offsets: Vec<u8>) -> Vec<u8> {
        let table = part(*b"stbl", &[part(*b"stsz", sizes), offsets].concat());
        let media = part(
            *b"minf",
            &[part(*track.first_chunk().unwrap(), &[0; 12]), table].concat(),
        );
        part(*b"trak", &part(*b"mdia", &media))
    }

    fn numbers(numbers: &[u32]) -> Vec<u8> {
        numbers
            .iter()
            .flat_map(|number| number.to_be_bytes())
            .collect()
    }

    fn filmed(video: Vec<u8>) -> Vec<u8> {
        let sound = index(
            b"smhd",
            &numbers(&[0, 0, 1, 9]),
            part(*b"stco", &numbers(&[0, 1, 50])),
        );
        [
            part(*b"ftyp", b"isom"),
            part(*b"mdat", &vec![7; LARGE]),
            part(*b"moov", &[sound, video].concat()),
        ]
        .concat()
    }

    #[test]
    fn only_the_first_frame_of_a_video_is_taken() {
        let long = [numbers(&[0, 1, 0]), numbers(&[30_000_000])].concat();
        for (sizes, offsets, start) in [
            (
                [0, 0, 2, 900_000, 5],
                part(*b"stco", &numbers(&[0, 1, 5000])),
                5000,
            ),
            ([0, 900_000, 2, 0, 0], part(*b"co64", &long), 30_000_000),
        ] {
            let film = filmed(index(b"vmhd", &numbers(&sizes), offsets));
            let (content, taken) =
                shorten_with(&film, |bytes, read| Excerpt::of_first_frame(bytes, read));

            assert_eq!(content.len(), film.len());
            assert!(content[start..start + 900_000] == film[start..start + 900_000]);
            assert!(taken < 1_000_000, "{taken}");
        }
    }

    #[test]
    fn the_beginning_is_taken_when_the_first_frame_is_unknown() {
        let beyond = part(*b"stco", &numbers(&[0, 1, u32::MAX]));
        for video in [
            Vec::new(),
            index(
                b"vmhd",
                &numbers(&[0, 0, 0]),
                part(*b"stco", &numbers(&[0, 1, 50])),
            ),
            index(b"vmhd", &numbers(&[0, 0, 1, 900]), beyond),
            index(
                b"vmhd",
                &numbers(&[0, 0, 1, 17 * 1024 * 1024]),
                part(*b"stco", &numbers(&[0, 1, 50])),
            ),
        ] {
            let film = filmed(video);
            let (content, taken) =
                shorten_with(&film, |bytes, read| Excerpt::of_first_frame(bytes, read));
            assert!(taken < 7 * 1024 * 1024, "{taken}");
            assert!(content[..6 * 1024 * 1024] == film[..6 * 1024 * 1024]);
        }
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

    proptest! {
        #[test]
        fn a_small_video_is_taken_as_it_is(film in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert_eq!(shorten(&film).0, film);
        }

        #[test]
        fn any_index_is_safe_to_read(bytes in prop::collection::vec(any::<u8>(), 0..80)) {
            let kinds = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsz"];
            let nested = kinds.iter().rev().fold(bytes, |inner, kind| part(**kind, &inner));
            film::first_frame(&nested);
        }
    }
}
