use blikk_core::item::{Item, ItemId, Kind, Library, LocalTime};
use rune::{Color, El, Transition, Tx, col, el, row, text};

use crate::days::moment_label;
use crate::grid::{self, Tiled};
use crate::icons::Icon;
use crate::layout::Tile;
use crate::pictures::Picture;
use crate::preferences::ROW_HEIGHTS;
use crate::selection::Selection;
use crate::shell::{MARGIN, Scene, photos_width};
use crate::state::{Route, State};
use crate::texts::{number, say, say_count};
use crate::theme::{self, CONTROL, Palette, RADIUS, SMALL_ICON, TILE_RADIUS};
use crate::widgets::{Look, button, enabled, icon_button, pressable, spinner};
use crate::{albums, dialogs, folders};

const CONTROLS: f32 = 340.0;
const NARROWEST: f32 = 0.5;
const WIDEST: f32 = 3.0;
const TITLE: f32 = 60.0;
const NOTICE: f32 = 44.0;
const NOTICE_GAP: f32 = 12.0;

pub(crate) fn heading_height(s: &State) -> f32 {
    let notices = s
        .hidden_by_drives()
        .iter()
        .fold(0.0, |height, _| height + NOTICE + NOTICE_GAP);
    TITLE + notices
}

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        state: s,
        palette: p,
        width,
        height,
    } = scene;
    grid::view::<Item>(scene, heading(s, p, photos_width(s)))
        .children(has_nothing(s).then(|| empty(s, p, *width, *height)))
        .children((!s.selection.is_empty()).then(|| selection_bar(s, p)))
}

fn has_nothing(s: &State) -> bool {
    s.shown.is_empty() && s.subfolders().is_empty() && !s.is_looking_into_folder()
}

impl Tiled for Item {
    type Id = ItemId;

    const KEY: &'static str = "photo-";

    fn id(&self) -> ItemId {
        self.id
    }

    fn number(id: ItemId) -> i64 {
        id.0
    }

    fn taken(&self) -> LocalTime {
        self.taken
    }

    fn aspect(&self) -> f32 {
        self.size
            .filter(|size| size.width > 0 && size.height > 0)
            .map_or(1.0, |size| {
                let [width, height] = [size.width, size.height]
                    .map(|side| f32::from(u16::try_from(side).unwrap_or(u16::MAX)));
                (width / height).clamp(NARROWEST, WIDEST)
            })
    }

    fn shown(s: &State) -> &[Self] {
        &s.shown
    }

    fn selection(s: &State) -> &Selection<ItemId> {
        &s.selection
    }

    fn select(s: &mut State, act: impl FnOnce(&mut Selection<ItemId>, &[Self])) {
        act(&mut s.selection, &s.shown);
    }

    fn draw(&self, s: &State, p: &Palette, tile: Tile, height: f32) -> El {
        let id = self.id;
        let picture = s.pictures.as_ref().map_or(Picture::Pending, |pictures| {
            pictures.thumbnail(self, height * s.scale)
        });
        let (what, badge) = match self.kind {
            Kind::Photo => (say!("kind.photo"), None),
            Kind::Live => (say!("kind.live"), Some(grid::badge(Icon::Live, None))),
            Kind::Video { milliseconds } => {
                (say!("kind.video"), Some(grid::video_badge(milliseconds)))
            }
        };
        pressable(
            el().key(Self::key(id)),
            "button",
            format!("{what}, {}", moment_label(self.taken)),
        )
        .absolute(tile.left, 0.0)
        .size(tile.width, height)
        .radius(TILE_RADIUS)
        .hover_group()
        .child(grid::face(p, picture, s.selection.contains(id)))
        .children(badge)
        .child(grid::mark(s, p, self))
        .on_press(move |s: &mut State, tx: &mut Tx| s.press_item(id, tx))
    }
}

pub(crate) fn sizes(s: &State, p: &Palette) -> [El; 2] {
    let step = s.preferences.row_height_step();
    [
        (
            Icon::ZoomOut,
            "smaller",
            say!("photos.smaller"),
            step > 0,
            step.saturating_sub(1),
        ),
        (
            Icon::ZoomIn,
            "larger",
            say!("photos.larger"),
            step + 1 < ROW_HEIGHTS.len(),
            step + 1,
        ),
    ]
    .map(|(icon, key, label, on, next)| {
        enabled(icon_button(p.soft, key, icon, label), on)
            .on_press(move |s: &mut State, tx: &mut Tx| s.set_row_height_step(next, tx))
    })
}

fn heading(s: &State, p: &Palette, width: f32) -> El {
    let title = match s.route {
        Route::Library(library) => s.library(library).map(|library| library.name.as_str()),
        Route::Album(album) => s.album(album).map(|album| album.name.as_str()),
        Route::Photos | Route::Albums | Route::Connect | Route::Import | Route::Settings => None,
    }
    .unwrap_or_else(|| say!("photos.title"));
    let title = match s.browsed().zip(s.browsed_folder()) {
        Some((library, folder)) => folders::path(p, (library, title), folder, width - CONTROLS),
        None => text(title)
            .role("heading")
            .font(theme::TITLE)
            .color(p.ink)
            .truncate(),
    };
    let folders = s.subfolders().len();
    let count = if s.shown.is_empty() && folders > 0 {
        say_count!("subfolders", folders)
    } else {
        say_count!("items", s.shown.len())
    };
    let album = match s.route {
        Route::Album(album) => Some(albums::actions(p, album)),
        Route::Photos
        | Route::Library(_)
        | Route::Albums
        | Route::Connect
        | Route::Import
        | Route::Settings => None,
    };
    let notices = s.hidden_by_drives().into_iter().map(|(library, hidden)| {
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
                text(say_count!("drives.plug_in", hidden, library = library.name))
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
                        .child(title)
                        .child(text(count).font(theme::tabular(theme::BODY)).color(p.soft))
                        .children(reading(s, p)),
                )
                .children(album.into_iter().flatten())
                .children(folders::switch(s, p))
                .children(sizes(s, p)),
        )
        .children(notices)
}

fn reading(s: &State, p: &Palette) -> Option<El> {
    let is_shown = |library: &&Library| match s.route {
        Route::Library(shown) => shown == library.id,
        Route::Photos
        | Route::Album(_)
        | Route::Albums
        | Route::Connect
        | Route::Import
        | Route::Settings => true,
    };
    let (done, total) = s
        .libraries
        .iter()
        .filter(is_shown)
        .filter_map(|library| library.progress)
        .fold((0, 0), |(done, total), progress| {
            (done + progress.done, total + progress.total)
        });
    (total > 0).then(|| {
        row()
            .role("status")
            .shrink()
            .min_w(0.0)
            .gap(6.0)
            .items_center()
            .child(spinner(14.0, p.accent_text))
            .child(
                text(say!(
                    "photos.reading",
                    done = number(done),
                    total = number(total)
                ))
                .font(theme::tabular(theme::BODY))
                .color(p.soft)
                .truncate(),
            )
    })
}

fn empty(s: &State, p: &Palette, width: f32, height: f32) -> El {
    let is_hidden = !s.hidden_by_drives().is_empty();
    let is_importing = s.libraries.iter().any(|library| library.progress.is_some());
    let (title, note) = if is_hidden {
        (say!("photos.on_drive"), say!("photos.on_drive_note"))
    } else if matches!(s.route, Route::Album(_)) {
        (say!("albums.empty"), say!("albums.empty_note"))
    } else if is_importing {
        (say!("photos.looking"), say!("photos.looking_note"))
    } else {
        (say!("photos.none"), say!("photos.none_note"))
    };
    col()
        .absolute(0.0, 0.0)
        .size(width, height)
        .center()
        .gap(6.0)
        .inert()
        .child(
            if is_importing {
                spinner(40.0, p.soft)
            } else {
                Icon::Photos.draw(40.0).color(p.soft)
            }
            .mb(10.0),
        )
        .child(text(title).font(theme::HEADING).color(p.ink))
        .child(text(note).font(theme::BODY).color(p.soft))
}

fn selection_bar(s: &State, p: &Palette) -> El {
    let remove = match s.route {
        Route::Album(album) => Some(
            button(
                p,
                "remove-from-album",
                say!("albums.remove_from"),
                Look::Quiet,
            )
            .on_press(move |s: &mut State| {
                albums::remove_items(s, album, s.selection.in_order(&s.shown));
            }),
        ),
        Route::Photos
        | Route::Library(_)
        | Route::Albums
        | Route::Connect
        | Route::Import
        | Route::Settings => None,
    };
    row()
        .key("selection-bar")
        .pin(Some(0.0), None, Some(0.0), Some(MARGIN))
        .justify_center()
        .transition(Transition::offset(0.0, 16.0).combined(Transition::opacity()))
        .child(
            row()
                .role("toolbar")
                .label(say!("selection.title"))
                .h(CONTROL + 12.0)
                .px(6.0)
                .gap(8.0)
                .items_center()
                .radius(CONTROL / 2.0 + 6.0)
                .fill(p.popup)
                .border(1.0, p.line)
                .shadow(8.0, 32.0, Color::BLACK.alpha(0.25))
                .child(
                    icon_button(
                        p.ink,
                        "clear-selection",
                        Icon::Close,
                        say!("selection.clear"),
                    )
                    .help_keys(["Esc"])
                    .on_press(|s: &mut State| s.selection.clear()),
                )
                .child(
                    text(say!("selection.count", count = number(s.selection.len())))
                        .role("status")
                        .font(theme::tabular(theme::BODY_STRONG))
                        .color(p.ink)
                        .pr(12.0),
                )
                .children(remove)
                .child(
                    pressable(row().key("add-to-album"), "button", say!("albums.add"))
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
                            text(say!("albums.add"))
                                .font(theme::BODY_STRONG)
                                .color(p.on_accent),
                        )
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            dialogs::choose_album(s, s.selection.in_order(&s.shown), tx);
                        }),
                ),
        )
}
