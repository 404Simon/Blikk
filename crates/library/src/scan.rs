use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, DirEntry, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use blikk_core::scanned::Scanned;

use crate::class::{Class, kind};
use crate::reconcile::{Found, Stamp};
use crate::scope::Scopes;

const STABLE_INODES: [u32; 5] = [
    0x0000_ef53,
    0x9123_683e,
    0x5846_5342,
    0xf2f5_2010,
    0x0102_1994,
];

const WINDOWS_ONLY: [&str; 2] = ["$RECYCLE.BIN", "System Volume Information"];

#[derive(Debug, Default)]
pub struct Scan {
    pub found: Vec<Found>,
    pub unreadable: Vec<PathBuf>,
    pub others: BTreeMap<String, u64>,
}

pub fn scan(root: &Path, scopes: &Scopes) -> io::Result<Scan> {
    scan_chosen(root, scopes, &Scanned::everything())
}

pub fn scan_chosen(root: &Path, scopes: &Scopes, scanned: &Scanned) -> io::Result<Scan> {
    fs::metadata(root)?;
    let mut walk = Walk {
        root,
        scanned,
        has_stable_inodes: has_stable_inodes(root)?,
        scan: Scan::default(),
    };
    for scope in scopes.iter() {
        walk.scope(scope);
    }
    Ok(walk.scan)
}

fn has_stable_inodes(root: &Path) -> io::Result<bool> {
    let kind = rustix::fs::statfs(root)?.f_type;
    Ok(u32::try_from(kind).is_ok_and(|kind| STABLE_INODES.contains(&kind)))
}

pub fn modified(metadata: &Metadata) -> i64 {
    metadata
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(metadata.mtime_nsec())
}

pub fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
        || WINDOWS_ONLY
            .iter()
            .any(|hidden| name.eq_ignore_ascii_case(hidden))
}

fn is_gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

struct Walk<'a> {
    root: &'a Path,
    scanned: &'a Scanned,
    has_stable_inodes: bool,
    scan: Scan,
}

impl Walk<'_> {
    fn scope(&mut self, scope: &Path) {
        match fs::symlink_metadata(self.root.join(scope)) {
            Ok(metadata) if metadata.is_dir() => self.folder(scope),
            Ok(metadata) if metadata.is_file() && Class::of(scope).is_some() => {
                let stamp = self.stamp(&metadata);
                self.scan.found.push(Found {
                    path: scope.to_owned(),
                    stamp,
                });
            }
            Ok(_) => {}
            Err(error) if is_gone(&error) => {}
            Err(_) => self.scan.unreadable.push(scope.to_owned()),
        }
    }

    fn folder(&mut self, folder: &Path) {
        let entries = fs::read_dir(self.root.join(folder))
            .and_then(Iterator::collect::<io::Result<Vec<DirEntry>>>);
        match entries {
            Ok(entries) => {
                for entry in entries {
                    self.entry(folder, &entry);
                }
            }
            Err(error) if is_gone(&error) => {}
            Err(_) => self.scan.unreadable.push(folder.to_owned()),
        }
    }

    fn entry(&mut self, folder: &Path, entry: &DirEntry) {
        let name = entry.file_name();
        if is_hidden(&name) {
            return;
        }
        let path = folder.join(name);
        let is_wanted = self.scanned.includes(folder);
        match entry.file_type() {
            Ok(entry_kind) if entry_kind.is_dir() => {
                if self.scanned.reaches(&path) {
                    self.folder(&path);
                }
            }
            Ok(_) | Err(_) if !is_wanted => {}
            Ok(entry_kind) if entry_kind.is_file() && Class::of(&path).is_none() => {
                *self.scan.others.entry(kind(&path)).or_default() += 1;
            }
            Ok(entry_kind) if entry_kind.is_file() => match entry.metadata() {
                Ok(metadata) => {
                    let stamp = self.stamp(&metadata);
                    self.scan.found.push(Found { path, stamp });
                }
                Err(error) if is_gone(&error) => {}
                Err(_) => self.scan.unreadable.push(path),
            },
            Ok(_) => {}
            Err(_) => self.scan.unreadable.push(path),
        }
    }

    fn stamp(&self, metadata: &Metadata) -> Stamp {
        Stamp {
            bytes: metadata.len(),
            modified: modified(metadata),
            inode: self.has_stable_inodes.then(|| metadata.ino()),
        }
    }
}
