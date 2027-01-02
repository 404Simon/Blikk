use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use blikk_core::fingerprint::Fingerprint;
use blikk_core::import::LeftOut;
use blikk_core::scanned::Scanned;
use blikk_library::scan::{is_hidden, modified, scan_chosen};
use blikk_library::scope::Scopes;

use crate::excerpt::Excerpt;
use crate::source::{Error, Extent, Listing, Moment, Obstacle, Result, Source, SourceFile, size};

const CHUNK: usize = 1024 * 1024;

pub struct Drive {
    root: PathBuf,
}

impl Drive {
    pub const fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn explain(&self, error: &io::Error) -> Error {
        if self.root.is_dir() {
            Error::unreadable(error)
        } else {
            Error::Disconnected
        }
    }
}

impl Source for Drive {
    fn reach(&mut self) -> Result<Option<Obstacle>> {
        Ok(None)
    }

    fn list(
        &mut self,
        scanned: &Scanned,
        on_found: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Listing> {
        let scan = scan_chosen(&self.root, &Scopes::everything(), scanned)
            .map_err(|error| self.explain(&error))?;
        if !self.root.is_dir() {
            return Err(Error::Disconnected);
        }
        on_found(u64::try_from(scan.found.len()).unwrap_or(u64::MAX))?;
        let files = scan
            .found
            .into_iter()
            .map(|found| SourceFile {
                modified: Some(found.stamp.modified),
                path: found.path,
                bytes: found.stamp.bytes,
            })
            .collect();
        Ok(Listing {
            files,
            left_out: LeftOut {
                kinds: scan.others,
                unreadable: scan.unreadable,
                ..LeftOut::default()
            },
        })
    }

    fn folders(
        &mut self,
        parent: &Path,
        on_found: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Vec<PathBuf>> {
        let entries = fs::read_dir(self.root.join(parent)).map_err(|error| self.explain(&error))?;
        let mut folders = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| self.explain(&error))?;
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_folder && !is_hidden(&entry.file_name()) {
                folders.push(parent.join(entry.file_name()));
            }
            on_found(size(&folders))?;
        }
        Ok(folders)
    }

    fn read(
        &mut self,
        file: &SourceFile,
        on_moment: &mut dyn FnMut(Moment<'_>) -> Result<()>,
    ) -> Result<()> {
        let mut source =
            File::open(self.root.join(&file.path)).map_err(|error| self.explain(&error))?;
        let mut chunk = vec![0; CHUNK];
        loop {
            match source.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => on_moment(Moment::Bytes(chunk.get(..count).unwrap_or_default()))?,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(self.explain(&error)),
            }
        }
        let metadata = source.metadata().map_err(|error| self.explain(&error))?;
        if file.modified == Some(modified(&metadata)) {
            Ok(())
        } else {
            Err(Error::Changed)
        }
    }

    fn fingerprint(&mut self, file: &SourceFile) -> Result<Fingerprint> {
        File::open(self.root.join(&file.path))
            .and_then(|file| Fingerprint::of_file(&file))
            .map_err(|error| self.explain(&error))
    }

    fn preview(&mut self, file: &SourceFile, _: Extent) -> Result<Excerpt> {
        let content = fs::read(self.root.join(&file.path));
        content
            .map(Excerpt::whole)
            .map_err(|error| self.explain(&error))
    }
}
