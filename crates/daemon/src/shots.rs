use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use blikk_core::import::{Shot, ShotId, ShotKind, ShotState};
use blikk_core::item::LocalTime;
use blikk_import::source::SourceFile;
use blikk_library::class::Class;
use blikk_library::imports::{Fingerprints, Imported, Original};
use blikk_library::reconcile::Known;

const SECOND: u64 = 1_000_000_000;
const CLOCK_STEP: u64 = 2 * SECOND;

pub(crate) struct Shots {
    files: Vec<Vec<SourceFile>>,
    ids: HashMap<PathBuf, ShotId>,
}

impl Shots {
    pub(crate) fn group(files: Vec<SourceFile>) -> Self {
        let mut groups = BTreeMap::<_, Vec<Vec<SourceFile>>>::new();
        for file in files {
            let stem = file.path.with_extension("");
            let group = groups.entry(stem.as_os_str().to_ascii_lowercase());
            let shots = group.or_default();
            match shots.iter_mut().find(|shot| !has_kind_of(shot, &file)) {
                Some(shot) => shot.push(file),
                None => shots.push(vec![file]),
            }
        }
        let mut shots: Vec<_> = groups.into_values().flatten().collect();
        for shot in &mut shots {
            shot.sort_by_key(|file| rank(&file.path));
        }
        shots.sort_by_key(|shot| std::cmp::Reverse(shot.first().and_then(|lead| lead.modified)));
        let ids = (0..)
            .map(ShotId)
            .zip(&shots)
            .flat_map(|(id, files)| files.iter().map(move |file| (file.path.clone(), id)))
            .collect();
        Self { files: shots, ids }
    }

    pub(crate) fn files(&self, id: ShotId) -> Option<&[SourceFile]> {
        let index = usize::try_from(id.0).ok()?;
        self.files.get(index).map(Vec::as_slice)
    }

    pub(crate) fn lead(&self, id: ShotId) -> Option<&SourceFile> {
        self.files(id)?.first()
    }

    pub(crate) fn find(&self, file: &Path) -> Option<ShotId> {
        self.ids.get(file).copied()
    }

    pub(crate) fn suspects(&self, seen: &Seen, fingerprints: &Fingerprints) -> Vec<SourceFile> {
        self.files
            .iter()
            .flatten()
            .filter(|file| fingerprints.contains_key(&file.bytes) && !seen.has(file))
            .cloned()
            .collect()
    }

    pub(crate) fn compare(&self, seen: &Seen) -> Vec<Shot> {
        (0..)
            .zip(&self.files)
            .map(|(index, files)| Shot {
                id: ShotId(index),
                kind: kind(files),
                taken: files
                    .first()
                    .and_then(|lead| lead.modified)
                    .map_or(LocalTime(0), blikk_media::local_time),
                bytes: files.iter().map(|file| file.bytes).sum(),
                state: if files.iter().all(|file| seen.has(file)) {
                    ShotState::Known
                } else {
                    ShotState::New
                },
            })
            .collect()
    }
}

fn has_kind_of(shot: &[SourceFile], file: &SourceFile) -> bool {
    let extension = |file: &SourceFile| file.path.extension().map(OsStr::to_ascii_lowercase);
    shot.iter().any(|known| extension(known) == extension(file))
}

fn rank(path: &Path) -> u8 {
    match Class::of(path) {
        Some(Class::Photo) => 0,
        Some(Class::Raw) => 1,
        Some(Class::Video) | None => 2,
    }
}

fn kind(files: &[SourceFile]) -> ShotKind {
    let is_video = |file: &SourceFile| Class::of(&file.path) == Some(Class::Video);
    if files.iter().all(is_video) {
        ShotKind::Video
    } else if files.iter().any(is_video) {
        ShotKind::Live
    } else {
        ShotKind::Photo
    }
}

pub(crate) struct Seen<'a> {
    in_library: HashMap<(OsString, u64), Vec<&'a Known>>,
    imported: HashMap<&'a Path, &'a Imported>,
    is_there: &'a dyn Fn(&Known) -> bool,
}

impl<'a> Seen<'a> {
    pub(crate) fn new(
        library: &'a [Known],
        imported: &'a [Imported],
        is_there: &'a dyn Fn(&Known) -> bool,
    ) -> Self {
        let mut in_library = HashMap::<_, Vec<_>>::new();
        for known in library {
            in_library
                .entry((name(&known.path), known.stamp.bytes))
                .or_default()
                .push(known);
        }
        let imported = imported
            .iter()
            .map(|imported| (imported.original.path.as_path(), imported))
            .collect();
        Self {
            in_library,
            imported,
            is_there,
        }
    }

    fn has(&self, file: &SourceFile) -> bool {
        let modified = file.modified.and_then(nanoseconds);
        let imported = self.imported.get(file.path.as_path());
        let imported = imported.is_some_and(
            |Imported {
                 original,
                 file: copy,
             }| {
                let is_same_time = match (original.modified, modified) {
                    (Some(one), Some(other)) => is_same_moment(one, other),
                    (None, None) => true,
                    _ => false,
                };
                original.bytes == file.bytes && is_same_time && (self.is_there)(copy)
            },
        );
        imported
            || modified.is_some_and(|modified| {
                let alike = self.in_library.get(&(name(&file.path), file.bytes));
                alike.into_iter().flatten().any(|known| {
                    is_same_moment(known.stamp.modified, modified) && (self.is_there)(known)
                })
            })
    }
}

fn name(path: &Path) -> OsString {
    path.file_name().unwrap_or_default().to_ascii_lowercase()
}

const fn is_same_moment(one: i64, other: i64) -> bool {
    one.abs_diff(other) <= CLOCK_STEP
}

pub(crate) fn nanoseconds(time: SystemTime) -> Option<i64> {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).ok(),
        Err(before) => i64::try_from(before.duration().as_nanos())
            .ok()
            .map(|nanoseconds| -nanoseconds),
    }
}

pub(crate) fn original(file: &SourceFile) -> Original {
    Original {
        path: file.path.clone(),
        bytes: file.bytes,
        modified: file.modified.and_then(nanoseconds),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use blikk_core::item::ItemId;
    use blikk_library::reconcile::Stamp;
    use proptest::prelude::*;

    use super::*;

    const HOUR: u64 = 3600;

    fn file(path: &str, bytes: u64, seconds: u64) -> SourceFile {
        SourceFile {
            path: path.into(),
            bytes,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
        }
    }

    fn known(path: &str, bytes: u64, seconds: i64) -> Known {
        Known {
            id: ItemId(1),
            path: path.into(),
            stamp: Stamp {
                bytes,
                modified: seconds * 1_000_000_000,
                inode: None,
            },
        }
    }

    fn states(files: &[SourceFile], library: &[Known], imported: &[Imported]) -> Vec<ShotState> {
        let seen = Seen::new(library, imported, &|_| true);
        let shots = Shots::group(files.to_vec()).compare(&seen);
        shots.into_iter().map(|shot| shot.state).collect()
    }

    #[test]
    fn files_of_one_shot_stay_together_led_by_the_photo() {
        let files = [
            file("DCIM/IMG_1.MOV", 3, 9),
            file("DCIM/IMG_1.DNG", 2, 9),
            file("DCIM/IMG_1.heic", 1, 9),
            file("DCIM/IMG_2.MP4", 5, 8),
            file("other/IMG_1.heic", 7, 7),
        ];
        let shots = Shots::group(files.to_vec());

        let lead = shots.lead(ShotId(0)).unwrap();
        assert_eq!(lead.path, Path::new("DCIM/IMG_1.heic"));
        assert_eq!(shots.find(Path::new("DCIM/IMG_2.MP4")), Some(ShotId(1)));
        assert_eq!(shots.find(Path::new("DCIM/IMG_1.DNG")), Some(ShotId(0)));
        let shots = shots.compare(&Seen::new(&[], &[], &|_| true));
        let seen: Vec<_> = shots.iter().map(|shot| (shot.kind, shot.bytes)).collect();
        assert_eq!(
            seen,
            [
                (ShotKind::Live, 6),
                (ShotKind::Video, 5),
                (ShotKind::Photo, 7)
            ]
        );
    }

    #[test]
    fn a_photo_in_the_library_is_known_whatever_its_folder() {
        let card = [file("DCIM/IMG_1.JPG", 5, 100 * HOUR)];
        let at = |seconds| [known("2024/trip/img_1.jpg", 5, seconds)];

        for seconds in [359_998, 360_000, 360_001] {
            assert_eq!(states(&card, &at(seconds), &[]), [ShotState::Known]);
        }
    }

    #[test]
    fn another_photo_with_the_same_name_and_size_is_new() {
        let card = [file("DCIM/DSC_1.NEF", 5, 100 * HOUR)];

        for seconds in [360_200, 360_900, 363_600, 9_000_000] {
            let library = [known("2020/DSC_1.NEF", 5, seconds)];
            assert_eq!(states(&card, &library, &[]), [ShotState::New]);
        }
    }

    #[test]
    fn a_live_photo_without_its_clip_is_not_complete() {
        let phone = [file("IMG_1.HEIC", 5, 9), file("IMG_1.MOV", 6, 9)];
        let library = [known("IMG_1.HEIC", 5, 9)];

        assert_eq!(states(&phone, &library, &[]), [ShotState::New]);
    }

    #[test]
    fn a_photo_that_was_imported_before_is_known_by_its_copy() {
        let card = [file("DCIM/IMG_1.JPG", 5, 9)];
        let imported = |bytes| Imported {
            original: Original {
                bytes,
                ..original(&card[0])
            },
            file: known("2024/IMG_1 (2).JPG", 5, 9),
        };

        assert_eq!(states(&card, &[], &[imported(5)]), [ShotState::Known]);
        assert_eq!(states(&card, &[], &[imported(6)]), [ShotState::New]);
    }

    #[test]
    fn a_photo_is_new_when_its_copy_is_gone_from_the_disk() {
        let card = [file("DCIM/IMG_1.JPG", 5, 9)];
        let library = [known("IMG_1.JPG", 5, 9)];
        let imported = [Imported {
            original: original(&card[0]),
            file: known("IMG_1.JPG", 5, 9),
        }];
        let seen = Seen::new(&library, &imported, &|_| false);

        let shots = Shots::group(card.to_vec()).compare(&seen);
        assert_eq!(shots[0].state, ShotState::New);
    }

    proptest! {
        #[test]
        fn every_file_is_in_exactly_one_shot(
            paths in prop::collection::btree_set("[xy]/[abAB]\\.(jpg|JPG|dng|mov)", 0..20)
        ) {
            let files: Vec<_> = paths.iter().map(|path| file(path, 1, 1)).collect();
            let shots = Shots::group(files.clone());

            let mut grouped = Vec::new();
            for shot in shots.compare(&Seen::new(&[], &[], &|_| true)) {
                let files = shots.files(shot.id).unwrap();
                let extensions: BTreeSet<_> = files
                    .iter()
                    .map(|file| file.path.extension().unwrap().to_ascii_lowercase())
                    .collect();
                prop_assert_eq!(extensions.len(), files.len());
                grouped.extend(files.iter().map(|file| file.path.clone()));
            }
            grouped.sort();
            let mut all: Vec<_> = files.into_iter().map(|file| file.path).collect();
            all.sort();
            prop_assert_eq!(grouped, all);
        }
    }
}
