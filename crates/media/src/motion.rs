use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) fn start(xmp: &[u8], file_bytes: u64) -> Option<u64> {
    let xmp = String::from_utf8_lossy(xmp);
    let length = length_of_item(&xmp).or_else(|| number(&xmp, "MicroVideoOffset"))?;
    file_bytes.checked_sub(length).filter(|_| length > 0)
}

pub(crate) fn is_video_at(path: &Path, start: u64) -> bool {
    let mut header = [0; 8];
    let read = File::open(path).and_then(|mut file| {
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut header)
    });
    read.is_ok() && header.ends_with(b"ftyp")
}

fn length_of_item(xmp: &str) -> Option<u64> {
    let (before, after) = xmp.split_once("\"MotionPhoto\"")?;
    let (_, opened) = before.rsplit_once('<')?;
    let (rest, _) = after.split_once('>')?;
    number(opened, "Length").or_else(|| number(rest, "Length"))
}

fn number(text: &str, attribute: &str) -> Option<u64> {
    let (_, value) = text.split_once(&format!(":{attribute}=\""))?;
    value.split_once('"')?.0.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clip_of_a_current_phone_is_the_listed_item() {
        let xmp = br#"<Container:Item Item:Semantic="Primary" Item:Length="0"/>
            <Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="300"/>"#;

        assert_eq!(start(xmp, 1000), Some(700));
    }

    #[test]
    fn the_clip_of_an_older_phone_is_counted_from_the_end() {
        let xmp = br#"<rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="250"/>"#;

        assert_eq!(start(xmp, 1000), Some(750));
    }

    #[test]
    fn a_clip_larger_than_the_file_is_ignored() {
        let xmp = br#"<rdf:Description GCamera:MicroVideoOffset="2500"/>"#;

        assert_eq!(start(xmp, 1000), None);
    }
}
