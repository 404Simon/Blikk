use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use blikk_core::import::ShotId;
use blikk_core::item::Size;
use blikk_core::protocol::{Opened, Response};
use blikk_import::excerpt::Excerpt;
use blikk_import::process::Address;
use blikk_import::source::{Extent, SourceFile};
use blikk_library::class::Class;
use tempfile::TempDir;

use crate::cache;
use crate::hub::{Error, Hub, is_shown_directly};
use crate::imports::{Session, free_space, lock};
use crate::worker::{Outcome, Task};

const STEP: u64 = 8 * 1024 * 1024;
const MOST_KEPT: usize = 6;

type Shared = Arc<Mutex<Opening>>;

#[derive(Default)]
pub(crate) struct Openings(Mutex<VecDeque<(ShotId, Shared)>>);

struct Opening {
    folder: TempDir,
    received: u64,
    shown: Option<(Opened, Option<Size>)>,
}

impl Openings {
    fn of(&self, shot: ShotId, folder: &Path) -> io::Result<Shared> {
        let mut kept = lock(&self.0);
        let known = kept.iter().position(|(known, _)| *known == shot);
        let opening = match known.and_then(|index| kept.remove(index)) {
            Some((_, opening)) => opening,
            None => Arc::new(Mutex::new(Opening {
                folder: TempDir::new_in(folder)?,
                received: 0,
                shown: None,
            })),
        };
        kept.push_back((shot, Arc::clone(&opening)));
        if kept.len() > MOST_KEPT {
            kept.pop_front();
        }
        Ok(opening)
    }
}

impl Opening {
    fn receive(
        &mut self,
        files: &[SourceFile],
        read: impl Fn(&SourceFile, Extent) -> Result<Excerpt, Error>,
    ) -> Result<(), Error> {
        let mut left = STEP;
        let mut before = 0;
        for file in files {
            while let Some(at) = self.received.checked_sub(before)
                && at < file.bytes
                && left > 0
            {
                let length = left.min(file.bytes - at);
                let excerpt = read(file, Extent::Part { at, length })?;
                excerpt.write_to(&writable(&self.copy_of(file))?)?;
                self.received += length;
                left -= length;
            }
            before += file.bytes;
        }
        Ok(())
    }

    fn copy_of(&self, file: &SourceFile) -> PathBuf {
        let name = file.path.file_name().unwrap_or_default();
        self.folder.path().join(name)
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "this writes to the cache, never to a library"
)]
fn writable(copy: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(copy)
}

fn viewed(files: &[SourceFile]) -> Vec<SourceFile> {
    let mut files = files.iter();
    let lead = files.next();
    let clip = files.find(|file| Class::of(&file.path) == Some(Class::Video));
    lead.into_iter().chain(clip).cloned().collect()
}

impl Hub {
    pub(crate) fn open_shot(&self, shot: ShotId) -> Result<Response, Error> {
        let (session, listed) = self.open_listing()?;
        let files = viewed(listed.shots.files(shot).ok_or(Error::Gone)?);
        let folder = self.paths.cache.join(cache::OPENED);
        fs::create_dir_all(&folder)?;
        let opening = listed.openings.of(shot, &folder)?;
        let mut opening = lock(&opening);
        let (opened, size) = if let Some(shown) = &opening.shown {
            shown.clone()
        } else {
            let total = files.iter().map(|file| file.bytes).sum();
            let copies = match &listed.address {
                Address::Drive(root) => files.iter().map(|file| root.join(&file.path)).collect(),
                Address::Android { .. } | Address::Iphone { .. } => {
                    self.receive(&session, &mut opening, &files, total)?;
                    if opening.received < total {
                        let done = opening.received;
                        return Ok(Response::Arriving { done, total });
                    }
                    files.iter().map(|file| opening.copy_of(file)).collect()
                }
            };
            let shown = self.prepare(opening.folder.path(), copies, total)?;
            opening.shown.insert(shown).clone()
        };
        Ok(Response::ShotOpened { opened, size })
    }

    fn receive(
        &self,
        session: &Arc<Session>,
        opening: &mut Opening,
        files: &[SourceFile],
        total: u64,
    ) -> Result<(), Error> {
        let needed = total - opening.received;
        let missing = needed.saturating_sub(free_space(opening.folder.path())?);
        if missing > 0 {
            return Err(Error::ComputerFull(missing));
        }
        opening.receive(files, |file, extent| self.excerpt(session, file, extent))
    }

    fn prepare(
        &self,
        folder: &Path,
        copies: Vec<PathBuf>,
        bytes: u64,
    ) -> Result<(Opened, Option<Size>), Error> {
        let mut copies = copies.into_iter();
        let file = copies.next().ok_or(Error::Gone)?;
        let clip = copies.next();
        let (size, start) = match self.pool.run(Task::Inspect(file.clone())) {
            Outcome::Inspected(inspection) => (inspection.size, inspection.motion),
            Outcome::Written | Outcome::Failed(_) | Outcome::MissingCodec => (None, None),
        };
        let display = if is_shown_directly(&file)? {
            file.clone()
        } else {
            let target = folder.join("display.jpg");
            self.perform(Task::Convert {
                file: file.clone(),
                target: target.clone(),
            })?;
            target
        };
        let motion = match (clip, start) {
            (None, Some(start)) => {
                let target = folder.join("motion.mp4");
                self.perform(Task::ExtractMotion {
                    file: file.clone(),
                    start,
                    target: target.clone(),
                })?;
                Some(target)
            }
            (clip, _) => clip,
        };
        let opened = Opened {
            file,
            display,
            motion,
            bytes,
        };
        Ok((opened, size))
    }
}
