use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::source::{Error, Result, SourceFile};

use super::channel::Channel;
use super::explain;
use super::message::{broken, read_bytes};

const MAGIC: &[u8; 8] = b"CFA6LPAA";
const HEADER: u32 = 40;
const LARGEST_READ: u64 = 1024 * 1024;

const STATUS: u64 = 1;
const LIST: u64 = 3;
const DESCRIBE: u64 = 10;
const OPEN: u64 = 13;
const READ: u64 = 15;
const SEEK: u64 = 17;
const CLOSE: u64 = 20;

const READ_ONLY: u64 = 1;
const FROM_START: u64 = 0;

const SUCCESS: u64 = 0;
const NOT_FOUND: u64 = 8;
const NOT_CONNECTED: u64 = 11;
const TIMED_OUT: u64 = 12;

pub(super) struct Files {
    channel: Channel,
    asked: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Folder,
    Other,
}

pub(super) struct Description {
    pub(super) kind: Kind,
    pub(super) bytes: u64,
    pub(super) modified: Option<i64>,
}

impl Description {
    pub(super) const fn file(&self, path: PathBuf) -> SourceFile {
        SourceFile {
            path,
            bytes: self.bytes,
            modified: self.modified,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Opened(u64);

impl Files {
    pub(super) const fn new(channel: Channel) -> Self {
        Self { channel, asked: 0 }
    }

    pub(super) fn list(&mut self, folder: &Path) -> Result<Vec<OsString>> {
        let answer = self.ask(LIST, &[&on_phone(folder)])?;
        let names = answer.split(|byte| *byte == 0);
        Ok(names
            .filter(|name| !matches!(*name, b"" | b"." | b".."))
            .map(|name| OsString::from_vec(name.to_vec()))
            .collect())
    }

    pub(super) fn describe(&mut self, path: &Path) -> Result<Description> {
        let answer = self.ask(DESCRIBE, &[&on_phone(path)])?;
        let fields: Vec<_> = answer.split(|byte| *byte == 0).collect();
        let (pairs, _) = fields.as_chunks();
        let field = |wanted: &str| {
            let pair = pairs.iter().find(|[name, _]| *name == wanted.as_bytes());
            pair.and_then(|[_, value]| str::from_utf8(value).ok())
        };
        let missing = || Error::Unreadable("the phone does not describe it".to_owned());
        Ok(Description {
            kind: match field("st_ifmt").ok_or_else(missing)? {
                "S_IFREG" => Kind::File,
                "S_IFDIR" => Kind::Folder,
                _ => Kind::Other,
            },
            bytes: field("st_size")
                .and_then(|size| size.parse().ok())
                .ok_or_else(missing)?,
            modified: field("st_mtime").and_then(|time| time.parse().ok()),
        })
    }

    pub(super) fn open(&mut self, path: &Path) -> Result<Opened> {
        let answer = self.ask(OPEN, &[&READ_ONLY.to_le_bytes(), &on_phone(path)])?;
        let number = answer.first_chunk();
        let number = number.ok_or_else(|| explain(&broken("the phone opened nothing")))?;
        Ok(Opened(u64::from_le_bytes(*number)))
    }

    pub(super) fn read(&mut self, Opened(file): Opened, most: u64) -> Result<Vec<u8>> {
        let most = most.min(LARGEST_READ);
        let answer = self.ask(READ, &[&file.to_le_bytes(), &most.to_le_bytes()])?;
        Ok(answer)
    }

    pub(super) fn seek(&mut self, Opened(file): Opened, offset: u64) -> Result<()> {
        let fields = [file, FROM_START, offset].map(u64::to_le_bytes);
        self.ask(SEEK, &[fields.as_flattened()]).map(drop)
    }

    pub(super) fn close(&mut self, Opened(file): Opened) -> Result<()> {
        self.ask(CLOSE, &[&file.to_le_bytes()]).map(drop)
    }

    fn ask(&mut self, operation: u64, parameters: &[&[u8]]) -> Result<Vec<u8>> {
        let (given, answer) = self
            .exchange(operation, &parameters.concat())
            .map_err(|error| explain(&error))?;
        if given != STATUS {
            return Ok(answer);
        }
        match answer.first_chunk().copied().map(u64::from_le_bytes) {
            Some(SUCCESS) => Ok(answer),
            Some(NOT_FOUND) => Err(Error::Changed),
            Some(NOT_CONNECTED | TIMED_OUT) => Err(Error::Unresponsive),
            Some(code) => Err(Error::Unreadable(format!("the phone gave error {code}"))),
            None => Err(explain(&broken("the phone gave an error without a code"))),
        }
    }

    fn exchange(&mut self, operation: u64, parameters: &[u8]) -> io::Result<(u64, Vec<u8>)> {
        let number = self.asked;
        self.asked += 1;
        let length =
            u64::from(HEADER) + u64::try_from(parameters.len()).map_err(io::Error::other)?;
        let header = [length, length, number, operation].map(u64::to_le_bytes);
        let packet = [MAGIC, header.as_flattened(), parameters].concat();
        self.channel.write_all(&packet)?;
        self.channel.flush()?;

        let mut magic = [0; 8];
        self.channel.read_exact(&mut magic)?;
        let mut fields = [[0; 8]; 4];
        self.channel.read_exact(fields.as_flattened_mut())?;
        let [length, _, answered, operation] = fields.map(u64::from_le_bytes);
        if magic != *MAGIC || answered != number {
            return Err(broken("the phone answered another question"));
        }
        let length = length.checked_sub(HEADER.into());
        let length = length.and_then(|length| u32::try_from(length).ok());
        let length = length.ok_or_else(|| broken("the phone sent an impossible length"))?;
        Ok((operation, read_bytes(&mut self.channel, length)?))
    }
}

fn on_phone(path: &Path) -> Vec<u8> {
    [OsStr::new("/"), path.as_os_str()]
        .map(OsStrExt::as_bytes)
        .concat()
}
