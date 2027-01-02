use std::env;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use plist::{Dictionary, Value};
use serde::de::DeserializeOwned;

use super::message::{self, broken, dictionary};

const SOCKET: &str = "/var/run/usbmuxd";
const VARIABLE: &str = "USBMUXD_SOCKET_ADDRESS";
const UNIX: &[u8] = b"UNIX:";
const VERSION: u32 = 1;
const PLIST: u32 = 8;
const HEADER: u32 = 16;
const DONE: u64 = 0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Muxer {
    socket: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    Arrived { udid: String, device: u32 },
    Left { device: u32 },
}

impl Muxer {
    pub(super) fn find() -> io::Result<Self> {
        let Some(address) = env::var_os(VARIABLE) else {
            return Ok(Self::at(Path::new(SOCKET)));
        };
        let socket = address.as_encoded_bytes().strip_prefix(UNIX);
        let socket = socket.ok_or_else(|| {
            let reason = format!("{VARIABLE} does not start with UNIX:");
            io::Error::new(io::ErrorKind::InvalidInput, reason)
        })?;
        Ok(Self::at(Path::new(&OsString::from_vec(socket.to_vec()))))
    }

    pub(super) fn at(socket: &Path) -> Self {
        Self {
            socket: socket.to_owned(),
        }
    }

    pub(super) fn socket(&self) -> &Path {
        &self.socket
    }

    pub(super) fn is_reachable(&self) -> io::Result<()> {
        UnixStream::connect(&self.socket).map(drop)
    }

    fn ask(&self, request: &Dictionary) -> io::Result<(UnixStream, Dictionary)> {
        let mut socket = UnixStream::connect(&self.socket)?;
        socket.set_read_timeout(Some(message::PATIENCE))?;
        socket.set_write_timeout(Some(message::PATIENCE))?;
        send(&mut socket, 0, request)?;
        let (_, answer) = receive(&mut socket)?;
        Ok((socket, answer))
    }

    pub(super) fn buid(&self) -> io::Result<String> {
        let (_, mut answer) = self.ask(&dictionary([("MessageType", "ReadBUID".into())]))?;
        let buid = answer.remove("BUID").and_then(Value::into_string);
        buid.ok_or_else(|| broken("usbmuxd has no BUID"))
    }

    pub(super) fn record<T: DeserializeOwned>(&self, udid: &str) -> io::Result<Option<T>> {
        let (_, answer) = self.ask(&dictionary([
            ("MessageType", "ReadPairRecord".into()),
            ("PairRecordID", udid.into()),
        ]))?;
        let record = answer.get("PairRecordData").and_then(Value::as_data);
        Ok(record.and_then(|record| plist::from_bytes(record).ok()))
    }

    pub(super) fn save(&self, udid: &str, device: u32, record: &Dictionary) -> io::Result<()> {
        let (_, answer) = self.ask(&dictionary([
            ("MessageType", "SavePairRecord".into()),
            ("PairRecordID", udid.into()),
            ("PairRecordData", Value::Data(message::to_xml(record)?)),
            ("DeviceID", device.into()),
        ]))?;
        match number(&answer) {
            Some(DONE) => Ok(()),
            _ => Err(broken("usbmuxd did not store the pairing")),
        }
    }

    pub(super) fn connect(&self, device: u32, port: u16) -> io::Result<UnixStream> {
        let (socket, answer) = self.ask(&dictionary([
            ("MessageType", "Connect".into()),
            ("DeviceID", device.into()),
            ("PortNumber", port.to_be().into()),
        ]))?;
        match number(&answer) {
            Some(DONE) => Ok(socket),
            _ => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    pub(super) fn listen(&self) -> io::Result<Listening> {
        let (socket, answer) = self.ask(&dictionary([("MessageType", "Listen".into())]))?;
        if number(&answer) != Some(DONE) {
            return Err(broken("usbmuxd does not tell about phones"));
        }
        socket.set_read_timeout(None::<Duration>)?;
        Ok(Listening(socket))
    }
}

pub(super) struct Listening(UnixStream);

impl Listening {
    pub(super) fn next(&mut self) -> io::Result<Event> {
        loop {
            let (_, message) = receive(&mut self.0)?;
            if let Some(event) = event(&message) {
                return Ok(event);
            }
        }
    }
}

fn event(message: &Dictionary) -> Option<Event> {
    let device = message.get("DeviceID")?.as_unsigned_integer()?;
    let device = u32::try_from(device).ok()?;
    match message.get("MessageType")?.as_string()? {
        "Attached" => {
            let properties = message.get("Properties")?.as_dictionary()?;
            let connection = properties.get("ConnectionType")?.as_string()?;
            let udid = properties.get("SerialNumber")?.as_string()?.to_owned();
            (connection == "USB").then_some(Event::Arrived { udid, device })
        }
        "Detached" => Some(Event::Left { device }),
        _ => None,
    }
}

fn number(answer: &Dictionary) -> Option<u64> {
    answer.get("Number")?.as_unsigned_integer()
}

pub(crate) fn send(socket: &mut UnixStream, tag: u32, message: &Dictionary) -> io::Result<()> {
    let body = message::to_xml(message)?;
    let length = u32::try_from(body.len()).map_err(io::Error::other)? + HEADER;
    let mut packet = Vec::with_capacity(body.len() + 16);
    for field in [length, VERSION, PLIST, tag] {
        packet.extend(field.to_le_bytes());
    }
    packet.extend(body);
    socket.write_all(&packet)
}

pub(crate) fn receive(socket: &mut UnixStream) -> io::Result<(u32, Dictionary)> {
    let mut header = [[0; 4]; 4];
    socket.read_exact(header.as_flattened_mut())?;
    let [length, _, _, tag] = header.map(u32::from_le_bytes);
    let length = length.checked_sub(HEADER);
    let length = length.ok_or_else(|| broken("usbmuxd sent a message that is too short"))?;
    Ok((tag, message::read_plist(socket, length)?))
}
