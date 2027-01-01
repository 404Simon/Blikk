use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::{Path, PathBuf};

use blikk_core::item::{Item, ItemId, Thumbnail};
use blikk_core::paths::Paths;
use rune::{Image, ImageCache, SurfaceFit, Waker};

const THUMBNAILS: usize = 400;
const PHOTOS: usize = 7;
const THUMBNAIL_EDGE: f32 = 512.0;

pub(crate) enum Picture {
    Shown(Image),
    Pending,
    Failed,
}

pub(crate) struct Pictures {
    cache: ImageCache,
    paths: Paths,
    thumbnails: RefCell<Recent<(ItemId, u32)>>,
    photos: RefCell<Recent<(PathBuf, Option<[u32; 2]>)>>,
    arriving: RefCell<Vec<Image>>,
}

impl Pictures {
    pub(crate) fn new(waker: Waker, paths: Paths) -> Self {
        Self {
            cache: ImageCache::new(waker),
            paths,
            thumbnails: RefCell::new(Recent::new(THUMBNAILS)),
            photos: RefCell::new(Recent::new(PHOTOS)),
            arriving: RefCell::default(),
        }
    }

    pub(crate) fn thumbnail(&self, item: &Item) -> Picture {
        let version = match item.thumbnail {
            Thumbnail::Pending => return Picture::Pending,
            Thumbnail::Failed => return Picture::Failed,
            Thumbnail::Ready { version } => version,
        };
        let image = self
            .thumbnails
            .borrow_mut()
            .get_or_load((item.id, version), || {
                let path = self.paths.thumbnail(item.id, version);
                self.cache.file(path, THUMBNAIL_EDGE, 1.0)
            });
        Picture::Shown(image)
    }

    pub(crate) fn fitted(&self, path: &Path, pixels: [f32; 2]) -> Image {
        let key = (path.to_owned(), Some(pixels.map(f32::to_bits)));
        self.photo(key, || {
            self.cache.file_resized(path, pixels, 1.0, SurfaceFit::Fit)
        })
    }

    pub(crate) fn whole(&self, path: &Path) -> Image {
        self.photo((path.to_owned(), None), || {
            self.cache.file(path, THUMBNAIL_EDGE, 1.0)
        })
    }

    fn photo(&self, key: (PathBuf, Option<[u32; 2]>), load: impl FnOnce() -> Image) -> Image {
        self.photos.borrow_mut().get_or_load(key, || {
            let image = load();
            self.arriving.borrow_mut().push(image.clone());
            image
        })
    }

    pub(crate) fn has_arrivals(&self) -> bool {
        let mut arriving = self.arriving.borrow_mut();
        let waiting = arriving.len();
        arriving.retain(|image| !image.is_ready() && image.error().is_none());
        arriving.len() != waiting
    }
}

struct Recent<Key> {
    capacity: usize,
    clock: u64,
    images: HashMap<Key, (Image, u64)>,
}

impl<Key: Clone + Eq + Hash> Recent<Key> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            clock: 0,
            images: HashMap::with_capacity(capacity + 1),
        }
    }

    fn get_or_load(&mut self, key: Key, load: impl FnOnce() -> Image) -> Image {
        self.clock += 1;
        let clock = self.clock;
        let (image, used) = self.images.entry(key).or_insert_with(|| (load(), clock));
        *used = clock;
        let image = image.clone();
        if self.images.len() > self.capacity {
            let oldest = self
                .images
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.images.remove(&oldest);
            }
        }
        image
    }
}
