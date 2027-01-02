use std::io::{self, Read, Write};
use std::time::Duration;

use plist::{Dictionary, Value};

pub(crate) const PATIENCE: Duration = Duration::from_secs(15);
const LARGEST: u32 = 16 * 1024 * 1024;

pub(crate) fn broken(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(crate) fn dictionary<const N: usize>(entries: [(&str, Value); N]) -> Dictionary {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

pub(crate) fn to_xml(message: &Dictionary) -> io::Result<Vec<u8>> {
    let mut xml = Vec::new();
    plist::to_writer_xml(&mut xml, message).map_err(io::Error::other)?;
    Ok(xml)
}

pub(crate) fn read_bytes(source: &mut impl Read, length: u32) -> io::Result<Vec<u8>> {
    if length > LARGEST {
        return Err(broken("the message is too long"));
    }
    let mut bytes = vec![0; usize::try_from(length).map_err(io::Error::other)?];
    source.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub(crate) fn read_plist(source: &mut impl Read, length: u32) -> io::Result<Dictionary> {
    plist::from_bytes(&read_bytes(source, length)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(crate) fn send(channel: &mut impl Write, message: &Dictionary) -> io::Result<()> {
    let body = to_xml(message)?;
    let length = u32::try_from(body.len()).map_err(io::Error::other)?;
    channel.write_all(&[&length.to_be_bytes(), body.as_slice()].concat())?;
    channel.flush()
}

pub(crate) fn receive(channel: &mut impl Read) -> io::Result<Dictionary> {
    let mut length = [0; 4];
    channel.read_exact(&mut length)?;
    read_plist(channel, u32::from_be_bytes(length))
}
