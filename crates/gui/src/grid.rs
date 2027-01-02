use std::hash::Hash;
use std::rc::Rc;

use blikk_core::item::LocalTime;
use jiff::civil::Date;
use rune::{Color, El, GrowthSpec, LoopSpec, ScrollSpec, Tx, col, el, row, text};

use crate::days::{day_label, duration_label, moment_label, today};
use crate::folders;
use crate::icons::Icon;
use crate::layout::{Content, Day, GAP, HEADER, Row, Tile};
use crate::pictures::Picture;
use crate::scroll::TIMELINE;
use crate::scrubber;
use crate::selection::Selection;
use crate::shell::{MARGIN, Scene, photos_width};
use crate::state::State;
use crate::texts::say;
use crate::theme::{self, Palette, TILE_RADIUS};
use crate::widgets::pressable;

const CHECK: f32 = 20.0;
const BADGE: f32 = 22.0;
const PULSE_SECONDS: f64 = 1.4;
pub(crate) const CHECK_KEY: &str = "check-";
pub(crate) const DAY_KEY: &str = "select-day-";

pub(crate) trait Tiled: Sized + 'static {
    type Id: Copy + Eq + Hash + 'static;

    const KEY: &'static str;

    fn id(&self) -> Self::Id;
    fn number(id: Self::Id) -> i64;
    fn taken(&self) -> LocalTime;
    fn aspect(&self) -> f32;
    fn shown(s: &State) -> &[Self];
    fn selection(s: &State) -> &Selection<Self::Id>;
    fn select(s: &mut State, act: impl FnOnce(&mut Selection<Self::Id>, &[Self]));
    fn draw(&self, s: &State, p: &Palette, tile: Tile, height: f32) -> El;

    fn can_be_selected(&self) -> bool {
        true
    }

    fn key(id: Self::Id) -> String {
        format!("{}{}", Self::KEY, Self::number(id))
    }
}

pub(crate) fn view<T: Tiled>(scene: &Scene, heading: El) -> El {
    let Scene {
        state: s,
        palette: p,
        width,
        height,
    } = scene;
    let p = *p;
    let today = today();
    let track = scrubber::track(*height);
    let layout = Rc::clone(&s.layout);
    let heights = Rc::clone(&s.layout);
    let keys = Rc::clone(&s.layout);
    let rows = col()
        .key("rows")
        .w(photos_width(s))
        .growth(GrowthSpec::default())
        .virtual_rows(
            s.layout.rows.len(),
            s.preferences.row_height(),
            move |s: &State, index| row_key::<T>(s, keys.rows.get(index)).into(),
            move |s: &State, index| match layout.rows.get(index) {
                Some(Row {
                    content: Content::Folders(shown),
                    ..
                }) => folders::cards(s, &p, shown.clone()),
                Some(Row {
                    content: Content::Days(days),
                    ..
                }) => {
                    let days = layout.days.get(days.clone()).unwrap_or_default();
                    el().w_full()
                        .h(HEADER)
                        .children(days.iter().map(|day| day_header::<T>(s, &p, day, today)))
                }
                Some(Row {
                    content: Content::Tiles(tiles),
                    height,
                    ..
                }) => el()
                    .w_full()
                    .h(*height)
                    .children(tiles.clone().filter_map(|index| {
                        let item = T::shown(s).get(index)?;
                        let tile = layout.tiles.get(index)?;
                        Some(item.draw(s, &p, *tile, height - GAP))
                    })),
                None => el(),
            },
        )
        .virtual_row_heights(move |_: &State, index| heights.rows.get(index).map(|row| row.height));
    let timeline = col()
        .key(format!("{TIMELINE}-{:?}-{:?}", s.route, s.browsed_folder()))
        .child(
            col()
                .key(TIMELINE)
                .size(*width, *height)
                .pl(MARGIN)
                .pb(MARGIN)
                .scroll(ScrollSpec::default())
                .on_scroll_offset(s.scroll.follow(track))
                .child(heading)
                .child(rows),
        );
    let has_items = !T::shown(s).is_empty();
    el().size(*width, *height)
        .child(timeline)
        .children(has_items.then(|| scrubber::view(s, &p, *height)))
}

fn row_key<T: Tiled>(s: &State, row: Option<&Row>) -> String {
    let (kind, item) = match row.map(|row| &row.content) {
        Some(Content::Folders(folders)) => return format!("folders-{}", folders.start),
        Some(Content::Days(days)) => (
            "day",
            s.layout.days.get(days.start).map(|day| day.items.start),
        ),
        Some(Content::Tiles(tiles)) => ("row", Some(tiles.start)),
        None => ("none", None),
    };
    let id = item
        .and_then(|item| T::shown(s).get(item))
        .map_or(0, |item| T::number(item.id()));
    format!("{kind}-{id}")
}

fn day_header<T: Tiled>(s: &State, p: &Palette, day: &Day, today: Date) -> El {
    let label = day_label(day.date, today);
    let items = day.items.clone();
    let shown = T::shown(s).get(items.clone()).unwrap_or_default();
    let is_selected = T::selection(s).has_all(shown);
    let first = shown.first().map_or(0, |item| T::number(item.id()));
    let check = check(p, is_selected);
    let check = if is_selected {
        check
    } else {
        check.group_opacity(0.0, 1.0)
    };
    pressable(
        row().key(format!("{DAY_KEY}{first}")),
        "checkbox",
        say!("date.select", date = label),
    )
    .checked(is_selected)
    .absolute(day.left, 6.0)
    .h(28.0)
    .max_w(day.width)
    .gap(8.0)
    .items_center()
    .hover_group()
    .child(text(label).font(theme::BODY_STRONG).color(p.ink).truncate())
    .child(check)
    .on_press(move |s: &mut State| {
        T::select(s, |selection, shown| {
            selection.toggle_all(shown.get(items.clone()).unwrap_or_default());
        });
    })
}

fn check(p: &Palette, is_on: bool) -> El {
    let (fill, ring) = if is_on {
        (p.accent, p.accent)
    } else {
        (Color::BLACK.alpha(0.35), Color::WHITE.alpha(0.9))
    };
    el().size(CHECK, CHECK)
        .center()
        .radius(CHECK / 2.0)
        .fill(fill)
        .border(1.5, ring)
        .children(is_on.then(|| Icon::Check.draw(12.0).color(p.on_accent)))
}

pub(crate) fn mark<T: Tiled>(s: &State, p: &Palette, item: &T) -> El {
    let id = item.id();
    let is_selected = T::selection(s).contains(id);
    let mark = pressable(
        el().key(format!("{CHECK_KEY}{}", T::number(id))),
        "checkbox",
        say!("date.select", date = moment_label(item.taken())),
    )
    .checked(is_selected)
    .tab_index(-1)
    .absolute(4.0, 4.0)
    .padding(4.0)
    .child(check(p, is_selected))
    .on_press(move |s: &mut State, tx: &mut Tx| press::<T>(s, id, tx));
    if T::selection(s).is_empty() {
        mark.group_opacity(0.0, 1.0)
    } else {
        mark
    }
}

pub(crate) fn press<T: Tiled>(s: &mut State, id: T::Id, tx: &Tx) {
    let is_range = tx.mods().shift;
    T::select(s, |selection, shown| {
        if is_range {
            selection.extend_to(shown, id);
        } else {
            selection.toggle(id);
        }
    });
}

pub(crate) fn face(p: &Palette, picture: Picture, is_selected: bool) -> El {
    let base = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(TILE_RADIUS)
        .clip_rounded(TILE_RADIUS)
        .fill(p.raised);
    let face = match picture {
        Picture::Shown(image) => base.pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
        Picture::Pending => base.looping(LoopSpec::opacity(PULSE_SECONDS, 0.0, 0.45, 1.0)),
        Picture::Failed => base
            .center()
            .child(Icon::Unreadable.draw(theme::ICON).color(p.soft)),
    };
    let edge = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(TILE_RADIUS)
        .border(1.0, p.ink.alpha(0.08));
    let face = face.child(edge);
    if is_selected { face.scale(0.9) } else { face }
}

pub(crate) fn badge(icon: Icon, label: Option<&str>) -> El {
    row()
        .pin(None, None, Some(6.0), Some(6.0))
        .h(BADGE)
        .px(7.0)
        .gap(4.0)
        .items_center()
        .radius(BADGE / 2.0)
        .fill(Color::BLACK.alpha(0.55))
        .inert()
        .a11y_hidden()
        .child(icon.draw(12.0).color(Color::WHITE))
        .children(label.map(|label| {
            text(label)
                .font(theme::tabular(theme::TINY_STRONG))
                .color(Color::WHITE)
        }))
}

pub(crate) fn video_badge(milliseconds: u32) -> El {
    badge(Icon::Play, Some(&duration_label(milliseconds)))
}
