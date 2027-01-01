use blikk_core::item::{Album, AlbumId, Item, ItemId};
use blikk_core::protocol::Request;
use rune::{El, ScrollSpec, SurfaceFit, Tx, col, el, row, text};

use crate::dialogs::{self, Dialog};
use crate::icons::Icon;
use crate::numbers::float;
use crate::photos::counted;
use crate::pictures::Picture;
use crate::shell::{MARGIN, Scene};
use crate::state::{Route, State};
use crate::theme::{self, Palette};
use crate::widgets::{Look, button, icon_button, pressable};

const TITLE: f32 = 60.0;
const COVER: f32 = 168.0;
const GAP: f32 = 16.0;
const MOST_COLUMNS: usize = 64;
const COVER_RADIUS: f32 = 10.0;

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        state: s,
        palette: p,
        width,
        height,
    } = scene;
    let inner = width - MARGIN * 2.0;
    let columns = (1..=MOST_COLUMNS)
        .take_while(|columns| float(*columns) * (COVER + GAP) - GAP <= inner)
        .last()
        .unwrap_or(1);
    let cover = (inner - GAP * float(columns - 1)) / float(columns);
    let online = s.online();
    let covers = s.albums.iter().map(|album| {
        let first = s
            .timeline
            .items()
            .iter()
            .find(|item| online.contains(&item.library) && album.items.contains(&item.id));
        card(s, p, album, first, cover)
    });
    col()
        .key("albums")
        .size(*width, *height)
        .px(MARGIN)
        .scroll(ScrollSpec::default())
        .child(
            row()
                .w_full()
                .h(TITLE)
                .items_center()
                .justify_between()
                .child(
                    text("Albums")
                        .role("heading")
                        .font(theme::TITLE)
                        .color(p.ink),
                )
                .child(
                    button(p, "new-album", "New album", Look::Primary).on_press(
                        |s: &mut State, tx: &mut Tx| dialogs::name_album(s, Vec::new(), tx),
                    ),
                ),
        )
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(GAP)
                .pb(MARGIN)
                .children(covers),
        )
        .children(s.albums.is_empty().then(|| {
            text("Albums collect photos from all your libraries. The files stay where they are.")
                .font(theme::BODY)
                .color(p.soft)
                .wrap()
        }))
}

fn card(s: &State, p: &Palette, album: &Album, first: Option<&Item>, size: f32) -> El {
    let id = album.id;
    let face = el()
        .size(size, size)
        .radius(COVER_RADIUS)
        .clip_rounded(COVER_RADIUS)
        .fill(p.raised)
        .center();
    let picture = first
        .zip(s.pictures.as_ref())
        .map(|(item, pictures)| pictures.thumbnail(item, size * s.scale));
    let face = match picture {
        Some(Picture::Shown(image)) => face.pixels_fit(image.pixels(), SurfaceFit::Fill),
        Some(Picture::Pending | Picture::Failed) | None => {
            face.child(Icon::Album.draw(32.0).color(p.soft))
        }
    };
    let count = counted(album.items.len());
    pressable(
        col().key(format!("album-{}", id.0)),
        "link",
        format!("{}, {count}", album.name),
    )
    .w(size)
    .radius(COVER_RADIUS)
    .press_scale(0.98)
    .child(face)
    .child(
        text(album.name.as_str())
            .font(theme::BODY_STRONG)
            .color(p.ink)
            .truncate()
            .pt(10.0),
    )
    .child(text(count).font(theme::SMALL).color(p.soft))
    .on_press(move |s: &mut State, tx: &mut Tx| s.go_to(Route::Album(id), tx))
}

pub(crate) fn actions(p: &Palette, album: AlbumId) -> [El; 2] {
    [
        icon_button(p.soft, "rename-album", Icon::Edit, "Rename album")
            .on_press(move |s: &mut State, tx: &mut Tx| dialogs::rename_album(s, album, tx)),
        icon_button(p.soft, "delete-album", Icon::Trash, "Delete album")
            .on_press(move |s: &mut State| s.dialog = Some(Dialog::DeleteAlbum(album))),
    ]
}

pub(crate) fn remove_items(s: &mut State, album: AlbumId, items: Vec<ItemId>) {
    s.selection.clear();
    s.ask(Request::RemoveFromAlbum { album, items }, |_, _, _| {});
}
