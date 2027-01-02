use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const LARGEST: u64 = 2 * 1024 * 1024;
const ONLY_OWNER: u32 = 0o600;
const ONLY_OWNERS_FOLDER: u32 = 0o700;

pub(crate) struct Rolling {
    path: PathBuf,
    file: File,
    largest: u64,
}

impl Rolling {
    pub(crate) fn open(path: PathBuf) -> io::Result<Self> {
        Self::with_limit(path, LARGEST)
    }

    fn with_limit(path: PathBuf, largest: u64) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(ONLY_OWNERS_FOLDER)
                .create(folder)?;
        }
        Ok(Self {
            file: append_to(&path)?,
            path,
            largest,
        })
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the log has its own folder outside every library"
    )]
    fn roll(&mut self) -> io::Result<()> {
        match fs::rename(&self.path, self.path.with_extension("old.log")) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        self.file = append_to(&self.path)?;
        Ok(())
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the log has its own folder outside every library"
)]
fn append_to(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(ONLY_OWNER)
        .open(path)
}

impl Write for Rolling {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if self.file.metadata()?.len() >= self.largest {
            self.roll()?;
        }
        self.file.write(line)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn a_log_keeps_the_newest_lines_and_never_grows_past_its_limit() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("state/service.log");
        for _ in 0..3 {
            let mut log = Rolling::with_limit(path.clone(), 100).unwrap();
            for number in 0..50 {
                writeln!(log, "line {number:04}").unwrap();
            }
        }

        let older = fs::read_to_string(path.with_extension("old.log")).unwrap();
        let newer = fs::read_to_string(&path).unwrap();
        assert!(older.len() <= 110 && newer.len() <= 110);
        assert!(newer.ends_with("line 0049\n"));
        let lines: Vec<_> = older.lines().chain(newer.lines()).collect();
        assert!(lines.is_sorted(), "{lines:?}");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "this moves a log, not a photo")]
    fn a_log_goes_on_after_its_file_was_removed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("service.log");
        let mut log = Rolling::with_limit(path.clone(), 10).unwrap();
        writeln!(log, "more than the limit").unwrap();
        fs::rename(&path, folder.path().join("away")).unwrap();

        log.write_all(b"new\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");
    }

    #[test]
    fn only_the_owner_can_read_a_log() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("state/app.log");
        Rolling::open(path.clone()).unwrap();

        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }
}
