use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime};

use blikk_core::item::ItemId;

use crate::hub::{Error, Hub};

const THUMBNAILS: &str = "thumbnails";
pub(crate) const DISPLAY: &str = "display";
pub(crate) const MOTION: &str = "motion";
pub(crate) const IMPORT: &str = "import";
pub(crate) const OPENED: &str = "opened";
const KEPT: Duration = Duration::from_hours(30 * 24);

pub(crate) fn tidy(hub: &Arc<Hub>) {
    let hub = Arc::clone(hub);
    let started = SystemTime::now();
    thread::spawn(move || {
        if let Err(error) = remove_leftovers(&hub, started) {
            tracing::warn!("could not tidy the cache: {error}");
        }
    });
}

#[expect(
    clippy::disallowed_methods,
    reason = "this removes pictures from the cache, never from a library"
)]
fn remove_leftovers(hub: &Hub, started: SystemTime) -> Result<(), Error> {
    let versions = hub.versions()?;
    let cache = &hub.paths.cache;
    let long_ago = started.checked_sub(KEPT).unwrap_or(started);
    let thumbnails = entries(&cache.join(THUMBNAILS))?;
    let opened = [DISPLAY, MOTION].map(|folder| cache.join(folder));
    let previews = [cache.join(IMPORT)];
    for folder in thumbnails.iter().chain(&opened).chain(&previews) {
        let is_preview = previews.contains(folder);
        for file in entries(folder)? {
            let modified = fs::metadata(&file)?.modified()?;
            let is_unused = (is_preview || opened.contains(folder)) && modified < long_ago;
            let is_leftover = !is_preview && modified < started && !is_current(&file, &versions);
            if is_unused || is_leftover {
                fs::remove_file(&file)?;
            }
        }
    }
    for folder in entries(&cache.join(OPENED))? {
        if fs::metadata(&folder)?.modified()? < started {
            fs::remove_dir_all(folder)?;
        }
    }
    Ok(())
}

fn entries(folder: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(folder) {
        Ok(entries) => entries.map(|entry| Ok(entry?.path())).collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub(crate) fn name(id: ItemId, version: u32) -> String {
    format!("{}-{version:08x}", id.0)
}

fn is_current(file: &Path, versions: &HashMap<ItemId, u32>) -> bool {
    let Some(stem) = file.file_stem().and_then(|stem| stem.to_str()) else {
        return false;
    };
    let id = stem.split('-').next().and_then(|id| id.parse().ok());
    id.map(ItemId)
        .and_then(|id| Some(name(id, *versions.get(&id)?)))
        .is_some_and(|name| name == stem)
}
