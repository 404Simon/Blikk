use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::import::Device;

const CAMERA: &str = "DCIM";
const SCREENSHOTS: &str = "DCIM/Screenshots";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scanned(#[serde(with = "crate::raw")] BTreeMap<PathBuf, bool>);

impl Scanned {
    pub fn everything() -> Self {
        Self::from_iter([(PathBuf::new(), true)])
    }

    pub fn usual(device: &Device) -> Self {
        match device {
            Device::Android { .. } => {
                Self::from_iter([(CAMERA.into(), true), (SCREENSHOTS.into(), false)])
            }
            Device::Drive { .. } | Device::Iphone { .. } => Self::everything(),
        }
    }

    pub fn rules(&self) -> impl Iterator<Item = (&Path, bool)> {
        self.0.iter().map(|(path, is_in)| (path.as_path(), *is_in))
    }

    pub fn is_empty(&self) -> bool {
        !self.reaches(Path::new(""))
    }

    pub fn is_everything(&self) -> bool {
        *self == Self::everything()
    }

    pub fn includes(&self, folder: &Path) -> bool {
        let nearest = folder.ancestors().find_map(|folder| self.0.get(folder));
        nearest.copied().unwrap_or(false)
    }

    pub fn reaches(&self, folder: &Path) -> bool {
        self.includes(folder)
            || self
                .rules()
                .any(|(path, is_in)| is_in && path.starts_with(folder))
    }

    pub fn exceptions<'a>(&'a self, folder: &'a Path) -> impl Iterator<Item = &'a Path> {
        let is_included = self.includes(folder);
        self.rules()
            .filter(move |(path, is_in)| *is_in != is_included && path.starts_with(folder))
            .map(|(path, _)| path)
    }

    pub fn set(&mut self, folder: &Path, is_in: bool) {
        self.0.retain(|path, _| !path.starts_with(folder));
        if self.includes(folder) != is_in {
            self.0.insert(folder.to_owned(), is_in);
        }
    }
}

impl FromIterator<(PathBuf, bool)> for Scanned {
    fn from_iter<T: IntoIterator<Item = (PathBuf, bool)>>(rules: T) -> Self {
        Self(rules.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const FOLDERS: [&str; 7] = ["", "a", "a/b", "a/b/c", "a/d", "ab", "e"];

    fn android() -> Device {
        Device::Android {
            id: "phone".to_owned(),
        }
    }

    #[test]
    fn a_phone_is_scanned_for_what_its_camera_took() {
        let usual = Scanned::usual(&android());
        for (folder, is_included, is_reached) in [
            ("", false, true),
            ("DCIM", true, true),
            ("DCIM/Camera", true, true),
            ("DCIM/Screenshots", false, false),
            ("DCIM2", false, false),
            ("Pictures", false, false),
        ] {
            let folder = Path::new(folder);
            assert_eq!(usual.includes(folder), is_included, "{}", folder.display());
            assert_eq!(usual.reaches(folder), is_reached, "{}", folder.display());
        }
        assert!(!usual.is_everything() && !usual.is_empty());
    }

    #[test]
    fn a_folder_that_was_never_seen_follows_the_one_around_it() {
        let mut scanned = Scanned::usual(&android());
        scanned.set(Path::new("DCIM/Camera"), false);
        scanned.set(Path::new("DCIM/Camera"), true);

        assert_eq!(scanned, Scanned::usual(&android()));
        assert!(scanned.includes(Path::new("DCIM/Trip")));
    }

    #[test]
    fn nothing_is_left_after_the_last_folder_is_taken_out() {
        let mut scanned = Scanned::usual(&android());
        scanned.set(Path::new("DCIM"), false);

        assert!(scanned.is_empty());
        assert_eq!(scanned, Scanned::default());
    }

    proptest! {
        #[test]
        fn a_folder_changes_itself_and_its_contents_only(
            changes in prop::collection::vec((prop::sample::select(FOLDERS.as_slice()), any::<bool>()), 1..12),
        ) {
            let mut scanned = Scanned::default();
            for (changed, is_in) in changes {
                let before = scanned.clone();
                scanned.set(Path::new(changed), is_in);
                for folder in FOLDERS.map(Path::new) {
                    let expected = if folder.starts_with(changed) {
                        is_in
                    } else {
                        before.includes(folder)
                    };
                    prop_assert_eq!(scanned.includes(folder), expected);
                    let reached = FOLDERS
                        .map(Path::new)
                        .iter()
                        .any(|inner| inner.starts_with(folder) && scanned.includes(inner));
                    prop_assert_eq!(scanned.reaches(folder), reached);
                }
            }
        }
    }
}
