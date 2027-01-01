use std::fs::{self, DirEntry, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::class::Class;
use crate::reconcile::{Found, Stamp};

const STABLE_INODES: [u32; 5] = [
    0x0000_ef53,
    0x9123_683e,
    0x5846_5342,
    0xf2f5_2010,
    0x0102_1994,
];

#[derive(Debug, Default)]
pub struct Scan {
    pub found: Vec<Found>,
    pub unreadable: Vec<PathBuf>,
}

pub fn scan(root: &Path, scope: &Path) -> io::Result<Scan> {
    fs::metadata(root)?;
    let mut walk = Walk {
        root,
        has_stable_inodes: has_stable_inodes(root)?,
        scan: Scan::default(),
    };
    walk.folder(scope);
    Ok(walk.scan)
}

fn has_stable_inodes(root: &Path) -> io::Result<bool> {
    let kind = rustix::fs::statfs(root)?.f_type;
    Ok(u32::try_from(kind).is_ok_and(|kind| STABLE_INODES.contains(&kind)))
}

struct Walk<'a> {
    root: &'a Path,
    has_stable_inodes: bool,
    scan: Scan,
}

impl Walk<'_> {
    fn folder(&mut self, folder: &Path) {
        let entries = fs::read_dir(self.root.join(folder))
            .and_then(Iterator::collect::<io::Result<Vec<DirEntry>>>);
        match entries {
            Ok(entries) => {
                for entry in entries {
                    self.entry(folder, &entry);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => self.scan.unreadable.push(folder.to_owned()),
        }
    }

    fn entry(&mut self, folder: &Path, entry: &DirEntry) {
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".") {
            return;
        }
        let path = folder.join(name);
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => self.folder(&path),
            Ok(kind) if kind.is_file() && Class::of(&path).is_some() => match entry.metadata() {
                Ok(metadata) => {
                    let stamp = self.stamp(&metadata);
                    self.scan.found.push(Found { path, stamp });
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => self.scan.unreadable.push(path),
            },
            Ok(_) => {}
            Err(_) => self.scan.unreadable.push(path),
        }
    }

    fn stamp(&self, metadata: &Metadata) -> Stamp {
        Stamp {
            bytes: metadata.len(),
            modified: metadata
                .mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(metadata.mtime_nsec()),
            inode: self.has_stable_inodes.then(|| metadata.ino()),
        }
    }
}
