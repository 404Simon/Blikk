use rune::prefs::Prefs;

const THEME: &str = "theme";
const SIDEBAR: &str = "sidebar";
const ROW_HEIGHT: &str = "row_height";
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

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

pub(crate) struct Preferences {
    store: Prefs,
    pub(crate) theme: Theme,
    pub(crate) has_sidebar: bool,
    row_height: usize,
}

impl Preferences {
    pub(crate) fn new(store: Prefs) -> Self {
        let theme = store.get::<String>(THEME).unwrap_or_default();
        Self {
            theme: Theme::ALL
                .into_iter()
                .find(|known| known.label() == theme)
                .unwrap_or_default(),
            has_sidebar: store.get(SIDEBAR).unwrap_or(true),
            row_height: store
                .get::<u32>(ROW_HEIGHT)
                .and_then(|index| usize::try_from(index).ok())
                .filter(|index| *index < ROW_HEIGHTS.len())
                .unwrap_or(USUAL_ROW_HEIGHT),
            store,
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        drop(self.store.set(THEME, theme.label()));
    }

    pub(crate) fn toggle_sidebar(&mut self) {
        self.has_sidebar = !self.has_sidebar;
        drop(self.store.set(SIDEBAR, &self.has_sidebar));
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
            drop(
                self.store
                    .set(ROW_HEIGHT, &u32::try_from(step).unwrap_or_default()),
            );
        }
        changed
    }
}
