use std::io::{self, Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;

const LARGEST: u32 = 256 * 1024 * 1024;

pub fn write(writer: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let body = postcard::to_stdvec(message).map_err(io::Error::other)?;
    let length = u32::try_from(body.len())
        .ok()
        .filter(|length| *length <= LARGEST)
        .ok_or_else(|| io::Error::other("the message is too large"))?;
    let mut bytes = Vec::with_capacity(body.len() + 4);
    bytes.extend(length.to_le_bytes());
    bytes.extend(body);
    writer.write_all(&bytes)?;
    writer.flush()
}

pub fn read<T: DeserializeOwned>(reader: &mut impl Read) -> io::Result<Option<T>> {
    let mut length = [0; 4];
    match reader.read_exact(&mut length) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    let length = u32::from_le_bytes(length);
    if length > LARGEST {
        return Err(io::Error::other("the message is too large"));
    }
    let mut body = Vec::new();
    reader.take(length.into()).read_to_end(&mut body)?;
    postcard::from_bytes(&body)
        .map(Some)
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_arrive_in_order_until_the_stream_ends() {
        let mut stream = Vec::new();
        write(&mut stream, &"one").unwrap();
        write(&mut stream, &"two").unwrap();

        let mut reader = stream.as_slice();
        assert_eq!(read::<String>(&mut reader).unwrap().unwrap(), "one");
        assert_eq!(read::<String>(&mut reader).unwrap().unwrap(), "two");
        assert_eq!(read::<String>(&mut reader).unwrap(), None);
    }

    #[test]
    fn a_cut_off_or_oversized_frame_is_an_error() {
        let mut stream = Vec::new();
        write(&mut stream, &"hello").unwrap();
        stream.pop();

        assert!(read::<String>(&mut stream.as_slice()).is_err());
        assert!(read::<String>(&mut [0xff; 8].as_slice()).is_err());
    }
}
