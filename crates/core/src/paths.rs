use std::env;
use std::path::{Path, PathBuf};

use crate::item::ItemId;

const ITEMS_PER_FOLDER: i64 = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub state: PathBuf,
    pub runtime: PathBuf,
}

#[derive(Debug, thiserror::Error)]
#[error("{0} is not set")]
pub struct Missing(&'static str);

impl Paths {
    pub fn find() -> Result<Self, Missing> {
        let home = || absolute("HOME").ok_or(Missing("HOME"));
        Ok(Self {
            data: match absolute("XDG_DATA_HOME") {
                Some(data) => data,
                None => home()?.join(".local/share"),
            }
            .join("blikk"),
            cache: match absolute("XDG_CACHE_HOME") {
                Some(cache) => cache,
                None => home()?.join(".cache"),
            }
            .join("blikk"),
            state: match absolute("XDG_STATE_HOME") {
                Some(state) => state,
                None => home()?.join(".local/state"),
            }
            .join("blikk"),
            runtime: absolute("XDG_RUNTIME_DIR")
                .ok_or(Missing("XDG_RUNTIME_DIR"))?
                .join("blikk"),
        })
    }

    pub fn within(root: &Path) -> Self {
        Self {
            data: root.join("data"),
            cache: root.join("cache"),
            state: root.join("state"),
            runtime: root.join("runtime"),
        }
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime.join("socket")
    }

    pub fn service_log(&self) -> PathBuf {
        self.state.join("service.log")
    }

    pub fn app_log(&self) -> PathBuf {
        self.state.join("app.log")
    }

    pub fn index(&self) -> PathBuf {
        self.data.join("index.db")
    }

    pub fn thumbnail(&self, id: ItemId, version: u32) -> PathBuf {
        let folder = id.0 / ITEMS_PER_FOLDER;
        self.cache
            .join(format!("thumbnails/{folder}/{}-{version:08x}.jpg", id.0))
    }
}

fn absolute(variable: &str) -> Option<PathBuf> {
    env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}
