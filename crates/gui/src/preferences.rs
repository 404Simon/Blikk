use std::sync::mpsc::{Sender, channel};
use std::thread;

use blikk_core::item::LibraryId;
use rune::prefs::{Prefs, PrefsError};
use rune_i18n::LocaleInfo;

use crate::texts::{self, I18N, say};

const THEME: &str = "theme";
const LANGUAGE: &str = "language";
const SIDEBAR: &str = "sidebar";
const ROW_HEIGHT: &str = "row_height";
const IMPORT_LIBRARY: &str = "import_library";
const FOLDERS: &str = "folders";
pub(crate) const ROW_HEIGHTS: [f32; 6] = [72.0, 104.0, 144.0, 192.0, 256.0, 360.0];
const USUAL_ROW_HEIGHT: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub(crate) const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    const fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::System => say!("settings.system"),
            Self::Light => say!("settings.light"),
            Self::Dark => say!("settings.dark"),
        }
    }
}

type Change = Box<dyn FnOnce(&mut Prefs) -> Result<(), PrefsError> + Send>;

pub(crate) struct Preferences {
    changes: Sender<Change>,
    pub(crate) theme: Theme,
    pub(crate) has_sidebar: bool,
    language: Option<&'static str>,
    row_height: usize,
    import_library: Option<LibraryId>,
    folders: Vec<i64>,
}

impl Preferences {
    pub(crate) fn new(mut store: Prefs) -> Self {
        let theme = store.get::<String>(THEME).unwrap_or_default();
        let (changes, requested) = channel::<Change>();
        let preferences = Self {
            theme: Theme::ALL
                .into_iter()
                .find(|known| known.name() == theme)
                .unwrap_or_default(),
            language: store.get::<String>(LANGUAGE).and_then(|language| {
                let mut known = I18N.locales().iter().map(LocaleInfo::id);
                known.find(|id| *id == language)
            }),
            has_sidebar: store.get(SIDEBAR).unwrap_or(true),
            row_height: store
                .get::<u32>(ROW_HEIGHT)
                .and_then(|index| usize::try_from(index).ok())
                .filter(|index| *index < ROW_HEIGHTS.len())
                .unwrap_or(USUAL_ROW_HEIGHT),
            import_library: store.get(IMPORT_LIBRARY).map(LibraryId),
            folders: store.get(FOLDERS).unwrap_or_default(),
            changes,
        };
        thread::spawn(move || {
            for change in requested {
                drop(change(&mut store));
            }
        });
        preferences
    }

    fn save(&self, change: impl FnOnce(&mut Prefs) -> Result<(), PrefsError> + Send + 'static) {
        drop(self.changes.send(Box::new(change)));
    }

    pub(crate) fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.save(move |store| store.set(THEME, theme.name()));
    }

    pub(crate) const fn language(&self) -> Option<&'static str> {
        self.language
    }

    pub(crate) fn set_language(&mut self, language: Option<&'static str>) {
        self.language = language;
        texts::speak(language);
        self.save(move |store| match language {
            Some(language) => store.set(LANGUAGE, language),
            None => store.remove(LANGUAGE),
        });
    }

    pub(crate) fn toggle_sidebar(&mut self) {
        self.has_sidebar = !self.has_sidebar;
        let has_sidebar = self.has_sidebar;
        self.save(move |store| store.set(SIDEBAR, &has_sidebar));
    }

    pub(crate) const fn import_library(&self) -> Option<LibraryId> {
        self.import_library
    }

    pub(crate) fn set_import_library(&mut self, library: LibraryId) {
        if self.import_library != Some(library) {
            self.import_library = Some(library);
            self.save(move |store| store.set(IMPORT_LIBRARY, &library.0));
        }
    }

    pub(crate) fn has_folders(&self, library: LibraryId) -> bool {
        self.folders.contains(&library.0)
    }

    pub(crate) fn set_folders(&mut self, library: LibraryId, as_folders: bool) {
        self.folders.retain(|known| *known != library.0);
        if as_folders {
            self.folders.push(library.0);
        }
        let folders = self.folders.clone();
        self.save(move |store| store.set(FOLDERS, &folders));
    }

    pub(crate) fn row_height(&self) -> f32 {
        ROW_HEIGHTS.get(self.row_height).copied().unwrap_or(144.0)
    }

    pub(crate) const fn row_height_step(&self) -> usize {
        self.row_height
    }

    pub(crate) fn set_row_height_step(&mut self, step: usize) -> bool {
        let step = step.min(ROW_HEIGHTS.len() - 1);
        let changed = step != self.row_height;
        if changed {
            self.row_height = step;
            let step = u32::try_from(step).unwrap_or_default();
            self.save(move |store| store.set(ROW_HEIGHT, &step));
        }
        changed
    }
}
