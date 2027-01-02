#![expect(
    clippy::disallowed_methods,
    reason = "this is the one place that adds files to a library and clears its own leftovers"
)]

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, FileTimes};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{Advice, AtFlags, CWD, RenameFlags, fadvise, linkat, renameat_with};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::source::{Error, Moment, Result, Source, SourceFile};

pub const UNFINISHED: &str = ".blikk-import";
const PART: &str = "blikk-part-";
const CHUNK: usize = 1024 * 1024;
const LONGEST_NAME: usize = 255;
const MOST_NAMES: usize = 10_000;

const TRY_AGAIN_AFTER: Duration = Duration::from_millis(20);

type Hash = [u8; 32];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placing {
    #[serde(with = "blikk_core::raw")]
    pub fetched: PathBuf,
    #[serde(with = "blikk_core::raw")]
    pub name: OsString,
    #[serde(with = "blikk_core::raw")]
    pub twins: Vec<PathBuf>,
}

struct Fetched {
    bytes: u64,
    hash: Hash,
}

pub struct Shelf {
    root: PathBuf,
    unfinished: PathBuf,
    next: u64,
    fetched: HashMap<PathBuf, Fetched>,
    _lock: File,
}

type OnReceived<'a> = dyn FnMut(u64, Option<&mut dyn Source>) -> Result<()> + 'a;

struct Spot {
    folder: PathBuf,
    stem: OsString,
    twin: Option<(usize, PathBuf)>,
}

impl Shelf {
    pub fn prepare(root: &Path) -> Result<PathBuf> {
        let unfinished = root.join(UNFINISHED);
        match fs::create_dir(&unfinished) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(Error::unwritable(error));
            }
            _ => {}
        }
        let metadata = fs::symlink_metadata(&unfinished).map_err(Error::unwritable)?;
        if metadata.is_dir() {
            Ok(unfinished)
        } else {
            Err(Error::Unwritable(io::ErrorKind::NotADirectory.into()))
        }
    }

    pub fn open(root: &Path, patience: Duration) -> Result<Self> {
        let unfinished = Self::prepare(root)?;
        let lock = File::open(&unfinished).map_err(Error::unwritable)?;
        wait_for(&lock, patience)?;
        let shelf = Self {
            root: root.to_owned(),
            unfinished,
            next: 0,
            fetched: HashMap::new(),
            _lock: lock,
        };
        shelf.remove_leftovers().map_err(Error::unwritable)?;
        Ok(shelf)
    }

    fn remove_leftovers(&self) -> io::Result<()> {
        for entry in fs::read_dir(&self.unfinished)? {
            let entry = entry?;
            let path = entry.path();
            let is_ours = path
                .file_stem()
                .and_then(OsStr::to_str)
                .and_then(|stem| stem.strip_prefix(PART))
                .is_some_and(|number| number.parse::<u64>().is_ok());
            if is_ours && entry.file_type()?.is_file() {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }

    pub fn fetch(
        &mut self,
        source: &mut dyn Source,
        file: &SourceFile,
        on_progress: &mut OnReceived<'_>,
    ) -> Result<PathBuf> {
        let (path, target) = self.create_partial(file)?;
        match receive(target, &path, source, file, on_progress) {
            Ok(hash) => {
                let bytes = file.bytes;
                self.fetched.insert(path.clone(), Fetched { bytes, hash });
                Ok(path)
            }
            Err(error) => {
                remove(&path)?;
                Err(error)
            }
        }
    }

    fn create_partial(&mut self, file: &SourceFile) -> Result<(PathBuf, File)> {
        loop {
            let mut path = self.unfinished.join(format!("{PART}{}", self.next));
            if let Some(extension) = file.path.extension() {
                path.set_extension(extension);
            }
            self.next += 1;
            match File::create_new(&path) {
                Ok(target) => return Ok((path, target)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(Error::unwritable(error)),
            }
        }
    }

    pub fn discard(&mut self) -> Result<()> {
        for (path, _) in self.fetched.drain() {
            remove(&path)?;
        }
        Ok(())
    }

    pub fn place(&mut self, files: &[Placing], folder: &Path) -> Result<Vec<PathBuf>> {
        if !is_inside(folder) {
            return Err(Error::Unwritable(io::ErrorKind::InvalidInput.into()));
        }
        for file in files {
            self.of(file)?;
        }
        for spot in spots(files, folder) {
            if let Some(places) = self.places(files, &spot)? {
                self.move_to(files, &places)?;
                return Ok(places);
            }
        }
        Err(Error::Raced)
    }

    fn places(&self, files: &[Placing], spot: &Spot) -> Result<Option<Vec<PathBuf>>> {
        let mut places = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            if let Some((_, twin)) = spot.twin.as_ref().filter(|(known, _)| *known == index) {
                if !self.is_same(file, twin)? {
                    return Ok(None);
                }
                places.push(twin.clone());
                continue;
            }
            let mut name = spot.stem.clone();
            if let Some(extension) = Path::new(&file.name).extension() {
                name.push(".");
                name.push(portable(extension));
            }
            let place = spot.folder.join(name);
            if !self.is_free_for(file, &place)? || has_name(&places, &place) {
                return Ok(None);
            }
            places.push(place);
        }
        Ok(Some(places))
    }

    fn is_free_for(&self, file: &Placing, place: &Path) -> Result<bool> {
        match fs::symlink_metadata(self.root.join(place)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(Error::unwritable(error)),
            Ok(_) => self.is_same(file, place),
        }
    }

    fn is_same(&self, file: &Placing, place: &Path) -> Result<bool> {
        let place = self.root.join(place);
        let fetched = self.of(file)?;
        let is_same = || -> io::Result<bool> {
            let metadata = fs::symlink_metadata(&place)?;
            Ok(metadata.is_file()
                && metadata.len() == fetched.bytes
                && hash_of(&place)? == fetched.hash)
        };
        match is_same() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            result => result.map_err(Error::unwritable),
        }
    }

    fn of(&self, file: &Placing) -> Result<&Fetched> {
        self.fetched
            .get(&file.fetched)
            .ok_or_else(|| Error::Unwritable(io::ErrorKind::NotFound.into()))
    }

    fn move_to(&mut self, files: &[Placing], places: &[PathBuf]) -> Result<()> {
        for (file, place) in files.iter().zip(places) {
            let place = self.root.join(place);
            let folder = place.parent().unwrap_or(&self.root);
            create_folder(&self.root, folder).map_err(Error::unwritable)?;
            if !add(&file.fetched, &place).map_err(Error::unwritable)? {
                if !self.is_same(file, &place)? {
                    return Err(Error::Raced);
                }
                sync(&place)?;
            }
            sync(folder)?;
        }
        for file in files {
            remove(&file.fetched)?;
            self.fetched.remove(&file.fetched);
        }
        Ok(())
    }
}

fn wait_for(lock: &File, patience: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) if started.elapsed() < patience => {
                thread::sleep(TRY_AGAIN_AFTER);
            }
            Err(fs::TryLockError::WouldBlock) => return Err(Error::Busy),
            Err(fs::TryLockError::Error(error)) => return Err(Error::unwritable(error)),
        }
    }
}

fn has_name(places: &[PathBuf], place: &Path) -> bool {
    places
        .iter()
        .any(|taken| taken.as_os_str().eq_ignore_ascii_case(place))
}

fn portable(name: &OsStr) -> String {
    let is_forbidden = |letter: char| letter.is_control() || r#""*/:<>?\|"#.contains(letter);
    name.to_string_lossy().replace(is_forbidden, "_")
}

fn is_inside(folder: &Path) -> bool {
    folder
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
}

fn spots<'a>(files: &'a [Placing], folder: &'a Path) -> impl Iterator<Item = Spot> + 'a {
    let twins = files
        .iter()
        .enumerate()
        .flat_map(|(index, file)| file.twins.iter().map(move |twin| (index, twin)));
    let beside_twins = twins.map(|(index, twin)| Spot {
        folder: twin.parent().unwrap_or_else(|| Path::new("")).to_owned(),
        stem: twin.file_stem().unwrap_or_default().to_owned(),
        twin: Some((index, twin.clone())),
    });
    let stem = files
        .first()
        .and_then(|file| Path::new(&file.name).file_stem())
        .map_or_else(String::new, portable);
    let extensions = files
        .iter()
        .filter_map(|file| Path::new(&file.name).extension())
        .map(|extension| portable(extension).len() + 1);
    let longest_stem = LONGEST_NAME.saturating_sub(extensions.max().unwrap_or_default());
    let in_folder = (1..=MOST_NAMES).map(move |number| {
        let suffix = if number > 1 {
            format!(" ({number})")
        } else {
            String::new()
        };
        let end = stem.floor_char_boundary(longest_stem.saturating_sub(suffix.len()));
        let stem = stem.get(..end).unwrap_or_default();
        Spot {
            folder: folder.to_owned(),
            stem: format!("{stem}{suffix}").into(),
            twin: None,
        }
    });
    beside_twins.chain(in_folder)
}

fn receive(
    mut target: File,
    path: &Path,
    source: &mut dyn Source,
    file: &SourceFile,
    on_progress: &mut OnReceived<'_>,
) -> Result<Hash> {
    let mut hash = Sha256::new();
    let mut received = 0;
    source.read(file, &mut |moment| {
        let bytes = match moment {
            Moment::Bytes(bytes) => bytes,
            Moment::Pause(source) => return on_progress(received, Some(source)),
        };
        target.write_all(bytes).map_err(Error::unwritable)?;
        hash.update(bytes);
        received += u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if received > file.bytes {
            return Err(Error::Changed);
        }
        on_progress(received, None)
    })?;
    if received != file.bytes {
        return Err(Error::Changed);
    }
    if let Some(modified) = file.time() {
        target
            .set_times(FileTimes::new().set_modified(modified))
            .map_err(Error::unwritable)?;
    }
    target.sync_all().map_err(Error::unwritable)?;
    let hash = hash.finalize().into();
    fadvise(&target, 0, None, Advice::DontNeed).map_err(|error| Error::unwritable(error.into()))?;
    if hash_of(path).map_err(Error::unwritable)? != hash {
        return Err(Error::Damaged);
    }
    Ok(hash)
}

fn hash_of(path: &Path) -> io::Result<Hash> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut chunk = vec![0; CHUNK];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Ok(hash.finalize().into()),
            Ok(count) => hash.update(chunk.get(..count).unwrap_or_default()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn create_folder(root: &Path, folder: &Path) -> io::Result<()> {
    if folder == root {
        return Ok(());
    }
    let parent = folder.parent().unwrap_or(root);
    create_folder(root, parent)?;
    match fs::create_dir(folder) {
        Ok(()) => File::open(parent)?.sync_all(),
        Err(_) if fs::symlink_metadata(folder).is_ok_and(|known| known.is_dir()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Err(io::ErrorKind::NotADirectory.into())
        }
        Err(error) => Err(error),
    }
}

fn add(from: &Path, to: &Path) -> io::Result<bool> {
    let added = match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Err(unsupported @ (Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP)) => {
            match linkat(CWD, from, CWD, to, AtFlags::empty()) {
                Err(Errno::PERM | Errno::OPNOTSUPP) => Err(unsupported),
                linked => linked,
            }
        }
        renamed => renamed,
    };
    match added {
        Ok(()) => Ok(true),
        Err(Errno::EXIST) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn sync(path: &Path) -> Result<()> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(Error::unwritable)
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::unwritable(error)),
        _ => Ok(()),
    }
}
