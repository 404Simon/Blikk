use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Photo,
    Raw,
    Video,
}

const PHOTOS: [&str; 12] = [
    "jpg", "jpeg", "jpe", "png", "webp", "gif", "bmp", "tif", "tiff", "avif", "heic", "heif",
];
const RAWS: [&str; 10] = [
    "rw2", "cr2", "nef", "arw", "dng", "orf", "pef", "raf", "srw", "rwl",
];
const VIDEOS: [&str; 10] = [
    "mp4", "mov", "m4v", "mkv", "webm", "avi", "3gp", "mts", "m2ts", "mpg",
];

impl Class {
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        let is_in = |extensions: &[&str]| extensions.contains(&extension.as_str());
        if is_in(&PHOTOS) {
            Some(Self::Photo)
        } else if is_in(&RAWS) {
            Some(Self::Raw)
        } else if is_in(&VIDEOS) {
            Some(Self::Video)
        } else {
            None
        }
    }
}
