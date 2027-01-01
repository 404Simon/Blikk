use std::rc::Rc;

use blikk_core::item::{Item, ItemId, Kind};
use rune::{Color, El, GrowthSpec, ScrollSpec, SurfaceFit, Transition, Tx, col, el, row, text};

use crate::days::{day_label, duration_label, moment_label, today};
use crate::icons::Icon;
use crate::layout::{Content, Day, HEADER, Row, Tile};
use crate::pictures::Picture;
use crate::preferences::ROW_HEIGHTS;
use crate::scroll::TIMELINE;
use crate::scrubber;
use crate::shell::{MARGIN, Scene, photos_width};
use crate::state::{Route, State};
use crate::theme::{self, CONTROL, Palette, RADIUS, SMALL_ICON, TILE_RADIUS};
use crate::widgets::{Look, button, enabled, icon_button, pressable};
use crate::{albums, dialogs};

const TITLE: f32 = 60.0;
const NOTICE: f32 = 44.0;
const NOTICE_GAP: f32 = 12.0;
const CHECK: f32 = 20.0;
const ITEM_KEY: &str = "photo-";

pub(crate) fn heading_height(s: &State) -> f32 {
    let notices = s
        .hidden_by_drives()
        .iter()
        .fold(0.0, |height, _| height + NOTICE + NOTICE_GAP);
    TITLE + notices
}

pub(crate) fn item_key(item: ItemId) -> String {
    format!("{ITEM_KEY}{}", item.0)
}

pub(crate) fn item_of_key(key: &str) -> Option<ItemId> {
    key.strip_prefix(ITEM_KEY)?.parse().ok().map(ItemId)
}

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        state: s,
        palette: p,
        width,
        height,
    } = scene;
    let p = *p;
    let inner = photos_width(s);
    let today = today();
    let track = scrubber::track(*height);
    let layout = Rc::clone(&s.layout);
    let heights = Rc::clone(&s.layout);
    let keys = Rc::clone(&s.layout);
    let rows = col()
        .key("rows")
        .w(inner)
        .growth(GrowthSpec::default())
        .virtual_rows(
            s.layout.rows.len(),
            s.preferences.row_height(),
            move |s: &State, index| row_key(s, keys.rows.get(index)).into(),
            move |s: &State, index| match layout.rows.get(index) {
                Some(Row {
                    content: Content::Days(days),
                    ..
                }) => {
                    let days = layout.days.get(days.clone()).unwrap_or_default();
                    el().w_full()
                        .h(HEADER)
                        .children(days.iter().map(|day| day_header(s, &p, day, today)))
                }
                Some(Row {
                    content: Content::Tiles(tiles),
                    height,
                    ..
                }) => el()
                    .w_full()
                    .h(*height)
                    .children(tiles.clone().filter_map(|index| {
                        let item = s.shown.get(index)?;
                        let tile = layout.tiles.get(index)?;
                        Some(photo(s, &p, item, *tile, height - crate::layout::GAP))
                    })),
                None => el(),
            },
        )
        .virtual_row_heights(move |_: &State, index| heights.rows.get(index).map(|row| row.height));
    let timeline = col().key(format!("{TIMELINE}-{:?}", s.route)).child(
        col()
            .key(TIMELINE)
            .size(*width, *height)
            .pl(MARGIN)
            .pb(MARGIN)
            .scroll(ScrollSpec::default())
            .on_scroll_offset(s.scroll.follow(track))
            .child(heading(s, &p, inner))
            .child(rows),
    );
    el().size(*width, *height)
        .child(timeline)
        .children(s.shown.is_empty().then(|| empty(s, &p, *width, *height)))
        .children((!s.shown.is_empty()).then(|| scrubber::view(s, &p, *height)))
        .children((!s.selection.is_empty()).then(|| selection_bar(s, &p)))
}

fn row_key(s: &State, row: Option<&Row>) -> String {
    let (kind, item) = match row.map(|row| &row.content) {
        Some(Content::Days(days)) => (
            "day",
            s.layout.days.get(days.start).map(|day| day.items.start),
        ),
        Some(Content::Tiles(tiles)) => ("row", Some(tiles.start)),
        None => ("none", None),
    };
    let id = item
        .and_then(|item| s.shown.get(item))
        .map_or(0, |item| item.id.0);
    format!("{kind}-{id}")
}

fn heading(s: &State, p: &Palette, width: f32) -> El {
    let title = match s.route {
        Route::Library(library) => s.library(library).map(|library| library.name.as_str()),
        Route::Album(album) => s.album(album).map(|album| album.name.as_str()),
        Route::Photos | Route::Albums | Route::Settings => None,
    }
    .unwrap_or("Photos");
    let step = s.preferences.row_height_step();
    let sizes = [
        (
            Icon::ZoomOut,
            "smaller",
            "Smaller photos",
            step > 0,
            step.saturating_sub(1),
        ),
        (
            Icon::ZoomIn,
            "larger",
            "Larger photos",
            step + 1 < ROW_HEIGHTS.len(),
            step + 1,
        ),
    ]
    .map(|(icon, key, label, on, next)| {
        enabled(icon_button(p.soft, key, icon, label), on)
            .on_press(move |s: &mut State, tx: &mut Tx| s.set_row_height_step(next, tx))
    });
    let album = match s.route {
        Route::Album(album) => Some(albums::actions(p, album)),
        Route::Photos | Route::Library(_) | Route::Albums | Route::Settings => None,
    };
    let notices = s.hidden_by_drives().into_iter().map(|(library, hidden)| {
        let photos = counted(hidden);
        row()
            .role("status")
            .w_full()
            .h(NOTICE)
            .mb(NOTICE_GAP)
            .px(14.0)
            .gap(12.0)
            .items_center()
            .radius(RADIUS)
            .fill(p.raised)
            .child(Icon::Drive.draw(theme::ICON).color(p.accent_text))
            .child(
                text(format!("Plug in “{}” to see {photos} more", library.name))
                    .font(theme::BODY_STRONG)
                    .color(p.ink)
                    .truncate()
                    .grow(1.0),
            )
    });
    col()
        .w(width)
        .h(heading_height(s))
        .child(
            row()
                .w_full()
                .h(TITLE)
                .items_center()
                .gap(4.0)
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .items_baseline()
                        .gap(12.0)
                        .child(
                            text(title)
                                .role("heading")
                                .font(theme::TITLE)
                                .color(p.ink)
                                .truncate(),
                        )
                        .child(
                            text(counted(s.shown.len()))
                                .font(theme::tabular(theme::BODY))
                                .color(p.soft),
                        ),
                )
                .children(album.into_iter().flatten())
                .children(sizes),
        )
        .children(notices)
}

pub(crate) fn counted(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{grouped} items")
    }
}

fn day_header(s: &State, p: &Palette, day: &Day, today: jiff::civil::Date) -> El {
    let label = day_label(day.date, today);
    let items = day.items.clone();
    let shown = s.shown.get(items.clone()).unwrap_or_default();
    let is_selected = s.selection.has_all(shown);
    let first = shown.first().map_or(0, |item| item.id.0);
    let check = check(p, is_selected);
    let check = if is_selected {
        check
    } else {
        check.group_opacity(0.0, 1.0)
    };
    pressable(
        row().key(format!("select-day-{first}")),
        "checkbox",
        format!("Select {label}"),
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
        let day = s.shown.get(items.clone()).unwrap_or_default();
        s.selection.toggle_all(day);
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

fn photo(s: &State, p: &Palette, item: &Item, tile: Tile, height: f32) -> El {
    let id = item.id;
    let is_selected = s.selection.contains(id);
    let picture = s.pictures.as_ref().map_or(Picture::Pending, |pictures| {
        pictures.thumbnail(item, height * s.scale)
    });
    let base = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(TILE_RADIUS)
        .clip_rounded(TILE_RADIUS)
        .fill(p.raised);
    let face = match picture {
        Picture::Shown(image) => base.pixels_fit(image.pixels(), SurfaceFit::Fill),
        Picture::Pending => base,
        Picture::Failed => base
            .center()
            .child(Icon::Unreadable.draw(theme::ICON).color(p.soft)),
    };
    let edge = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(TILE_RADIUS)
        .border(1.0, p.ink.alpha(0.08));
    let face = face.child(edge);
    let face = if is_selected { face.scale(0.9) } else { face };
    let what = match item.kind {
        Kind::Photo => "Photo",
        Kind::Live => "Live photo",
        Kind::Video { .. } => "Video",
    };
    let mark = pressable(
        el().key(format!("check-{}", id.0)),
        "checkbox",
        format!("Select {}", moment_label(item.taken)),
    )
    .checked(is_selected)
    .tab_index(-1)
    .absolute(4.0, 4.0)
    .padding(4.0)
    .child(check(p, is_selected))
    .on_press(move |s: &mut State, tx: &mut Tx| {
        if tx.mods().shift {
            s.selection.extend_to(&s.shown, id);
        } else {
            s.selection.toggle(id);
        }
    });
    let mark = if is_selected || !s.selection.is_empty() {
        mark
    } else {
        mark.group_opacity(0.0, 1.0)
    };
    pressable(
        el().key(item_key(id)),
        "button",
        format!("{what}, {}", moment_label(item.taken)),
    )
    .absolute(tile.left, 0.0)
    .size(tile.width, height)
    .radius(TILE_RADIUS)
    .hover_group()
    .child(face)
    .children(badge(item.kind))
    .child(mark)
    .on_press(move |s: &mut State, tx: &mut Tx| s.press_item(id, tx))
}

fn badge(kind: Kind) -> Option<El> {
    let (icon, label) = match kind {
        Kind::Photo => return None,
        Kind::Live => (Icon::Live, None),
        Kind::Video { milliseconds } => (Icon::Play, Some(duration_label(milliseconds))),
    };
    Some(
        row()
            .pin(None, None, Some(6.0), Some(6.0))
            .h(22.0)
            .px(7.0)
            .gap(4.0)
            .items_center()
            .radius(11.0)
            .fill(Color::BLACK.alpha(0.55))
            .inert()
            .a11y_hidden()
            .child(icon.draw(12.0).color(Color::WHITE))
            .children(label.map(|label| {
                text(label)
                    .font(theme::tabular(theme::TINY_STRONG))
                    .color(Color::WHITE)
            })),
    )
}

fn empty(s: &State, p: &Palette, width: f32, height: f32) -> El {
    let is_importing = s.libraries.iter().any(|library| library.progress.is_some());
    let (title, note) = if matches!(s.route, Route::Album(_)) {
        (
            "This album is empty",
            "Select photos and choose “Add to album”.",
        )
    } else if is_importing {
        ("Looking for photos", "They show up here as they are found.")
    } else {
        ("No photos here", "New photos show up here by themselves.")
    };
    col()
        .absolute(0.0, 0.0)
        .size(width, height)
        .center()
        .gap(6.0)
        .inert()
        .child(Icon::Photos.draw(40.0).color(p.soft).mb(10.0))
        .child(text(title).font(theme::HEADING).color(p.ink))
        .child(text(note).font(theme::BODY).color(p.soft))
}

fn selection_bar(s: &State, p: &Palette) -> El {
    let chosen = s.selection.in_order(&s.shown);
    let to_add = chosen.clone();
    let remove = match s.route {
        Route::Album(album) => Some(
            button(p, "remove-from-album", "Remove from album", Look::Quiet)
                .on_press(move |s: &mut State| albums::remove_items(s, album, chosen.clone())),
        ),
        Route::Photos | Route::Library(_) | Route::Albums | Route::Settings => None,
    };
    row()
        .key("selection-bar")
        .pin(Some(0.0), None, Some(0.0), Some(MARGIN))
        .justify_center()
        .transition(Transition::offset(0.0, 16.0).combined(Transition::opacity()))
        .child(
            row()
                .role("toolbar")
                .label("Selected photos")
                .h(CONTROL + 12.0)
                .px(6.0)
                .gap(8.0)
                .items_center()
                .radius(CONTROL / 2.0 + 6.0)
                .fill(p.popup)
                .border(1.0, p.line)
                .shadow(8.0, 32.0, Color::BLACK.alpha(0.25))
                .child(
                    icon_button(p.ink, "clear-selection", Icon::Close, "Clear selection")
                        .help_keys(["Esc"])
                        .on_press(|s: &mut State| s.selection.clear()),
                )
                .child(
                    text(format!("{} selected", s.selection.len()))
                        .role("status")
                        .font(theme::tabular(theme::BODY_STRONG))
                        .color(p.ink)
                        .pr(12.0),
                )
                .children(remove)
                .child(
                    pressable(row().key("add-to-album"), "button", "Add to album")
                        .h(CONTROL)
                        .px(14.0)
                        .gap(8.0)
                        .items_center()
                        .radius(CONTROL / 2.0)
                        .fill(p.accent)
                        .hover_fill(p.accent.mix(Color::WHITE, 0.1))
                        .press_scale(0.97)
                        .child(Icon::AlbumAdd.draw(SMALL_ICON).color(p.on_accent))
                        .child(
                            text("Add to album")
                                .font(theme::BODY_STRONG)
                                .color(p.on_accent),
                        )
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            dialogs::choose_album(s, to_add.clone(), tx);
                        }),
                ),
        )
}
