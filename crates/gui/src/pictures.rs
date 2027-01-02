use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::{Path, PathBuf};

use blikk_core::item::{Item, ItemId, Thumbnail};
use blikk_core::paths::Paths;
use rune::{GpuBudget, Image, ImageCache, ImageLimits, SurfaceFit, Waker};

const THUMBNAILS: usize = 3000;
const PREVIEWS: usize = 500;
const PHOTOS: usize = 5;
const LARGE: f32 = 512.0;
const SMALL: f32 = 256.0;
const USUAL_ASPECT: f32 = 1.5;
const OFF_SCREEN: GpuBudget = GpuBudget {
    resident: 192 * 1024 * 1024,
    volatile: 0,
};

pub(crate) enum Picture {
    Shown(Image),
    Pending,
    Failed,
}

pub(crate) struct Pictures {
    cache: ImageCache,
    paths: Paths,
    thumbnails: RefCell<Recent<(ItemId, u32, u32)>>,
    previews: RefCell<Recent<(PathBuf, u32)>>,
    photos: RefCell<Recent<(PathBuf, [u32; 2])>>,
    whole: RefCell<Recent<PathBuf>>,
    arriving: RefCell<Vec<Image>>,
}

impl Pictures {
    pub(crate) fn new(waker: Waker, paths: Paths) -> Self {
        ImageCache::set_gpu_budget(Some(OFF_SCREEN));
        let limits = ImageLimits::new().with_gpu_only(true);
        Self {
            cache: ImageCache::new(waker).with_default_limits(limits),
            paths,
            thumbnails: RefCell::new(Recent::new(THUMBNAILS)),
            previews: RefCell::new(Recent::new(PREVIEWS)),
            photos: RefCell::new(Recent::new(PHOTOS)),
            whole: RefCell::new(Recent::new(1)),
            arriving: RefCell::default(),
        }
    }

    pub(crate) fn thumbnail(&self, item: &Item, height: f32) -> Picture {
        let version = match item.thumbnail {
            Thumbnail::Pending => return Picture::Pending,
            Thumbnail::Failed | Thumbnail::MissingCodec => return Picture::Failed,
            Thumbnail::Ready { version } => version,
        };
        let edge = edge(height);
        let key = (item.id, version, edge.to_bits());
        let image = self.thumbnails.borrow_mut().get_or_load(key, || {
            let path = self.paths.thumbnail(item.id, version);
            self.cache
                .file_resized(path, [edge, edge], 1.0, SurfaceFit::Fit)
        });
        Picture::Shown(image)
    }

    pub(crate) fn preview(&self, path: &Path, height: f32) -> Picture {
        let edge = edge(height);
        let key = (path.to_owned(), edge.to_bits());
        Picture::Shown(self.previews.borrow_mut().get_or_load(key, || {
            self.cache
                .file_resized(path, [edge, edge], 1.0, SurfaceFit::Fit)
        }))
    }

    pub(crate) fn fitted(&self, path: &Path, pixels: [f32; 2]) -> Option<Image> {
        let key = (path.to_owned(), pixels.map(f32::to_bits));
        let mut photos = self.photos.borrow_mut();
        let mut others = photos.images.iter().filter(|((known, _), _)| known == path);
        if photos.images.contains_key(&key) || !others.any(|(_, (image, _))| is_loading(image)) {
            let image = photos.get_or_load(key, || {
                self.expect(self.cache.file_resized(path, pixels, 1.0, SurfaceFit::Fit))
            });
            if is_shown(&image) {
                return Some(image);
            }
        }
        photos
            .images
            .iter()
            .filter(|((known, _), (image, _))| known == path && is_shown(image))
            .max_by_key(|(_, (_, used))| *used)
            .map(|(_, (image, _))| image.clone())
    }

    pub(crate) fn is_unreadable(&self, path: &Path) -> bool {
        let photos = self.photos.borrow();
        let images = photos.images.iter();
        let mut images = images
            .filter(|((known, _), _)| known == path)
            .map(|(_, (image, _))| image)
            .peekable();
        images.peek().is_some() && images.all(|image| image.error().is_some())
    }

    pub(crate) fn whole(&self, path: &Path) -> Option<Image> {
        let image = self.whole.borrow_mut().get_or_load(path.to_owned(), || {
            self.expect(self.cache.file(path, LARGE, 1.0))
        });
        is_shown(&image).then_some(image)
    }

    fn expect(&self, image: Image) -> Image {
        self.arriving.borrow_mut().push(image.clone());
        image
    }

    pub(crate) fn forget_photos(&self) {
        self.photos.borrow_mut().images.clear();
        self.whole.borrow_mut().images.clear();
        self.arriving.borrow_mut().clear();
    }

    pub(crate) fn has_arrivals(&self) -> bool {
        let mut arriving = self.arriving.borrow_mut();
        let waiting = arriving.len();
        arriving.retain(|image| {
            if let Some(error) = image.error() {
                tracing::warn!("could not show a photo: {error}");
            }
            is_loading(image)
        });
        arriving.len() != waiting
    }
}

fn edge(height: f32) -> f32 {
    if height * USUAL_ASPECT <= SMALL {
        SMALL
    } else {
        LARGE
    }
}

fn is_loading(image: &Image) -> bool {
    !image.is_ready()
}

fn is_shown(image: &Image) -> bool {
    image.is_ready() && image.error().is_none()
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
