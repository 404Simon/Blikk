use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use blikk_core::fingerprint::Fingerprint;
use blikk_library::scan::scan;
use blikk_library::scope::Scopes;

use crate::source::{Error, Result, Source, SourceFile};

const CAMERA_FOLDER: &str = "DCIM";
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
    fn list(&mut self, on_found: &mut dyn FnMut(u64) -> Result<()>) -> Result<Vec<SourceFile>> {
        let mut scopes = Scopes::default();
        if self.root.join(CAMERA_FOLDER).is_dir() {
            scopes.add(CAMERA_FOLDER.into());
        } else {
            scopes = Scopes::everything();
        }
        let scan = scan(&self.root, &scopes).map_err(|error| self.explain(&error))?;
        if let Some(folder) = scan.unreadable.first() {
            let missing = io::Error::other(format!("{} is not readable", folder.display()));
            return Err(self.explain(&missing));
        }
        on_found(u64::try_from(scan.found.len()).unwrap_or(u64::MAX))?;
        Ok(scan
            .found
            .into_iter()
            .map(|found| SourceFile {
                modified: time_of(found.stamp.modified),
                path: found.path,
                bytes: found.stamp.bytes,
            })
            .collect())
    }

    fn read(
        &mut self,
        file: &SourceFile,
        on_bytes: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut source =
            File::open(self.root.join(&file.path)).map_err(|error| self.explain(&error))?;
        let mut chunk = vec![0; CHUNK];
        loop {
            match source.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => on_bytes(chunk.get(..count).unwrap_or_default())?,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(self.explain(&error)),
            }
        }
        let modified = source.metadata().and_then(|metadata| metadata.modified());
        let modified = modified.map_err(|error| self.explain(&error))?;
        if file.modified == Some(modified) {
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
}

fn time_of(nanoseconds: i64) -> Option<SystemTime> {
    let distance = Duration::from_nanos(nanoseconds.unsigned_abs());
    if nanoseconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(distance)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(distance)
    }
}
