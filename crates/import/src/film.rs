use std::iter;

pub(crate) const HEADER: u64 = 16;
const SHORT_HEADER: u64 = 8;

type Name = [u8; 4];

pub(crate) fn measure(header: &[u8], left: u64) -> Option<(Name, u64)> {
    let (short, rest) = header.split_first_chunk()?;
    let (kind, rest) = rest.split_first_chunk()?;
    let (length, smallest) = match u32::from_be_bytes(*short) {
        0 => (left, SHORT_HEADER),
        1 => (u64::from_be_bytes(*rest.first_chunk()?), HEADER),
        length => (length.into(), SHORT_HEADER),
    };
    (length >= smallest).then_some((*kind, length))
}

pub(crate) fn first_frame(index: &[u8]) -> Option<(u64, u64)> {
    let tracks = boxes(inside(index, *b"moov")?).filter(|(kind, _)| kind == b"trak");
    let media = |(_, track)| inside(inside(track, *b"mdia")?, *b"minf");
    let video = tracks
        .filter_map(media)
        .find(|media| inside(media, *b"vmhd").is_some())?;
    let table = inside(video, *b"stbl")?;
    let sizes = inside(table, *b"stsz")?;
    let length = match number(sizes, 4)? {
        0 if number(sizes, 8)? > 0 => number(sizes, 12)?,
        length => length,
    };
    let at = match inside(table, *b"stco") {
        Some(offsets) => number(offsets, 8)?.into(),
        None => u64::from_be_bytes(*inside(table, *b"co64")?.get(8..)?.first_chunk()?),
    };
    (length > 0).then_some((at, length.into()))
}

fn number(content: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*content.get(at..)?.first_chunk()?))
}

fn inside(content: &[u8], wanted: Name) -> Option<&[u8]> {
    boxes(content).find_map(|(kind, inner)| (kind == wanted).then_some(inner))
}

fn boxes(mut content: &[u8]) -> impl Iterator<Item = (Name, &[u8])> {
    iter::from_fn(move || {
        let left = u64::try_from(content.len()).ok()?;
        let (kind, length) = measure(content, left)?;
        let (found, rest) = content.split_at_checked(usize::try_from(length).ok()?)?;
        let is_long = found.starts_with(&1_u32.to_be_bytes());
        let header = if is_long { HEADER } else { SHORT_HEADER };
        content = rest;
        Some((kind, found.get(usize::try_from(header).ok()?..)?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_header_is_at_least_as_long_as_itself() {
        let header =
            |length: u64| [&[0, 0, 0, 1], b"mdat".as_slice(), &length.to_be_bytes()].concat();

        assert_eq!(measure(&header(15), 100), None);
        assert_eq!(measure(&header(16), 100), Some((*b"mdat", 16)));
    }
}
