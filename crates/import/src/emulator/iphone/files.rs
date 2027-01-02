use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::iphone::message::{broken, read_bytes};

use super::{Shared, lockdown};

const MAGIC: &[u8; 8] = b"CFA6LPAA";
const HEADER: u64 = 40;
const STATUS: u64 = 1;
const DATA: u64 = 2;
const OPENED: u64 = 14;
const POSITION: u64 = 19;

const LARGEST_READ: u64 = 4 * 1024 * 1024;

const SUCCESS: u64 = 0;
const UNKNOWN: u64 = 1;
const INVALID: u64 = 7;
const NOT_FOUND: u64 = 8;
const DENIED: u64 = 10;

type Answer = Result<(u64, Vec<u8>), u64>;

struct Conversation<'a> {
    shared: &'a Shared,
    files: HashMap<u64, File>,
    opened: u64,
}

pub(super) fn serve(socket: UnixStream, shared: &Shared) -> io::Result<()> {
    let mut channel = lockdown::secure(socket, shared)?;
    let mut conversation = Conversation {
        shared,
        files: HashMap::new(),
        opened: 0,
    };
    loop {
        let mut magic = [0; 8];
        channel.read_exact(&mut magic)?;
        let mut header = [[0; 8]; 4];
        channel.read_exact(header.as_flattened_mut())?;
        let [length, _, number, operation] = header.map(u64::from_le_bytes);
        let length = length
            .checked_sub(HEADER)
            .filter(|_| magic == *MAGIC)
            .and_then(|length| u32::try_from(length).ok())
            .ok_or_else(|| broken("this is not a request"))?;
        let parameters = read_bytes(&mut channel, length)?;
        let (operation, answer) = conversation
            .obey(operation, &parameters)
            .unwrap_or_else(|code| (STATUS, code.to_le_bytes().to_vec()));
        let length = HEADER + u64::try_from(answer.len()).map_err(io::Error::other)?;
        let head = if operation == DATA { HEADER } else { length };
        let header = [length, head, number, operation].map(u64::to_le_bytes);
        channel.write_all(&[MAGIC, header.as_flattened(), &answer].concat())?;
        channel.flush()?;
    }
}

impl Conversation<'_> {
    fn obey(&mut self, operation: u64, parameters: &[u8]) -> Answer {
        let (numbers, _) = parameters.as_chunks();
        let number = |index: usize| {
            let number = numbers.get(index).copied();
            number.map(u64::from_le_bytes).ok_or(INVALID)
        };
        match operation {
            3 => list(&self.path(parameters)?),
            10 => describe(&self.path(parameters)?),
            13 if number(0)? == 1 => {
                let path = self.path(parameters.get(8..).unwrap_or_default())?;
                let file = File::open(path).map_err(|error| code(&error))?;
                self.opened += 1;
                self.files.insert(self.opened, file);
                self.shared.opened_files.fetch_add(1, Ordering::Relaxed);
                Ok((OPENED, self.opened.to_le_bytes().to_vec()))
            }
            15 if number(1)? <= LARGEST_READ => {
                let most = self.shared.longest_read.load(Ordering::Relaxed);
                let mut bytes = Vec::new();
                let file = self.file(number(0)?)?;
                let read = file.take(number(1)?.min(most)).read_to_end(&mut bytes);
                read.map_err(|error| code(&error))?;
                Ok((DATA, bytes))
            }
            17 if number(1)? == 0 => {
                let position = SeekFrom::Start(number(2)?);
                let moved = self.file(number(0)?)?.seek(position);
                moved.map_err(|error| code(&error))?;
                Err(SUCCESS)
            }
            18 => {
                let position = self.file(number(0)?)?.stream_position();
                let position = position.map_err(|error| code(&error))?;
                Ok((POSITION, position.to_le_bytes().to_vec()))
            }
            20 => {
                self.files.remove(&number(0)?).ok_or(INVALID)?;
                self.shared.opened_files.fetch_sub(1, Ordering::Relaxed);
                Err(SUCCESS)
            }
            _ => {
                self.shared.has_been_changed.store(true, Ordering::Relaxed);
                Err(DENIED)
            }
        }
    }

    fn file(&mut self, number: u64) -> Result<&mut File, u64> {
        self.files.get_mut(&number).ok_or(INVALID)
    }

    fn path(&self, path: &[u8]) -> Result<PathBuf, u64> {
        let path = path.strip_suffix(b"\0").ok_or(INVALID)?;
        let path = path.strip_prefix(b"/").unwrap_or(path);
        let path = Path::new(OsStr::from_bytes(path));
        let is_inside = path
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        is_inside
            .then(|| self.shared.storage.join(path))
            .ok_or(DENIED)
    }
}

fn list(folder: &Path) -> Answer {
    let mut names = b".\0..\0".to_vec();
    for entry in fs::read_dir(folder).map_err(|error| code(&error))? {
        let entry = entry.map_err(|error| code(&error))?;
        names.extend(entry.file_name().as_bytes());
        names.push(0);
    }
    Ok((DATA, names))
}

fn describe(path: &Path) -> Answer {
    let metadata = fs::symlink_metadata(path).map_err(|error| code(&error))?;
    let kind = if metadata.is_dir() {
        "S_IFDIR"
    } else if metadata.is_symlink() {
        "S_IFLNK"
    } else {
        "S_IFREG"
    };
    let modified = metadata.mtime() * 1_000_000_000 + metadata.mtime_nsec();
    let fields = [
        ("st_size", metadata.size().to_string()),
        ("st_blocks", metadata.blocks().to_string()),
        ("st_nlink", metadata.nlink().to_string()),
        ("st_ifmt", kind.to_owned()),
        ("st_mtime", modified.to_string()),
        ("st_birthtime", modified.to_string()),
    ];
    let fields = fields.map(|(name, value)| format!("{name}\0{value}\0"));
    Ok((DATA, fields.concat().into_bytes()))
}

fn code(error: &io::Error) -> u64 {
    if error.kind() == io::ErrorKind::NotFound {
        NOT_FOUND
    } else {
        UNKNOWN
    }
}
