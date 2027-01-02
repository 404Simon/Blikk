use blikk_core::item::Item;
use rune::{El, SurfaceFit, col, el, text};

use crate::icons::Icon;
use crate::layout::Tile;
use crate::numbers::float;
use crate::pictures::Picture;
use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::pressable;

const SMALLEST: f32 = 168.0;
const MOST_COLUMNS: usize = 64;
const RADIUS: f32 = 10.0;
const NAME_GAP: f32 = 10.0;
pub(crate) const GAP: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cards {
    pub(crate) columns: usize,
    pub(crate) size: f32,
}

impl Cards {
    pub(crate) fn within(width: f32) -> Self {
        let columns = (1..=MOST_COLUMNS)
            .take_while(|columns| float(*columns) * (SMALLEST + GAP) - GAP <= width)
            .last()
            .unwrap_or(1);
        Self {
            columns,
            size: (width - GAP * float(columns - 1)) / float(columns),
        }
    }

    pub(crate) fn tile(self, index: usize) -> Tile {
        Tile {
            left: float(index % self.columns) * (self.size + GAP),
            width: self.size,
        }
    }

    pub(crate) fn row_height(self) -> f32 {
        let lines = theme::BODY_STRONG.line_height + theme::SMALL.line_height;
        (self.size + NAME_GAP + lines + GAP).round()
    }
}

pub(crate) struct Card<'a> {
    pub(crate) key: String,
    pub(crate) name: &'a str,
    pub(crate) count: String,
    pub(crate) cover: Option<&'a Item>,
    pub(crate) icon: Icon,
}

impl Card<'_> {
    pub(crate) fn draw(self, s: &State, p: &Palette, size: f32) -> El {
        let face = el()
            .size(size, size)
            .radius(RADIUS)
            .clip_rounded(RADIUS)
            .fill(p.raised)
            .center();
        let picture = self
            .cover
            .zip(s.pictures.as_ref())
            .map(|(item, pictures)| pictures.thumbnail(item, size * s.scale));
        let face = match picture {
            Some(Picture::Shown(image)) => face.pixels_fit(image.pixels(), SurfaceFit::Fill),
            Some(Picture::Pending | Picture::Failed) | None => {
                face.child(self.icon.draw(32.0).color(p.soft))
            }
        };
        pressable(
            col().key(self.key),
            "link",
            format!("{}, {}", self.name, self.count),
        )
        .w(size)
        .radius(RADIUS)
        .press_scale(0.98)
        .child(face)
        .child(
            text(self.name)
                .font(theme::BODY_STRONG)
                .color(p.ink)
                .truncate()
                .pt(NAME_GAP),
        )
        .child(text(self.count).font(theme::SMALL).color(p.soft))
    }
}
