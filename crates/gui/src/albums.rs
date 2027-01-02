use blikk_core::item::{Album, AlbumId, ItemId};
use blikk_core::protocol::Request;
use rune::{El, ScrollSpec, Tx, col, row, text};

use crate::cards::{Card, Cards, GAP};
use crate::dialogs::{self, Dialog};
use crate::icons::Icon;
use crate::shell::{MARGIN, Scene};
use crate::state::{Route, State};
use crate::texts::{say, say_count};
use crate::theme::{self, Palette};
use crate::widgets::{Look, button, icon_button};

const TITLE: f32 = 60.0;

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        state: s,
        palette: p,
        width,
        height,
    } = scene;
    let size = Cards::within(width - MARGIN * 2.0).size;
    let covers = s.albums.iter().map(|album| card(s, p, album, size));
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
                    text(say!("albums.title"))
                        .role("heading")
                        .font(theme::TITLE)
                        .color(p.ink),
                )
                .child(
                    button(p, "new-album", say!("albums.new"), Look::Primary).on_press(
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
            text(say!("albums.about"))
                .font(theme::BODY)
                .color(p.soft)
                .wrap()
        }))
}

fn card(s: &State, p: &Palette, album: &Album, size: f32) -> El {
    let id = album.id;
    let card = Card {
        key: format!("album-{}", id.0),
        name: &album.name,
        count: say_count!("items", album.items.len()),
        cover: s.covers.get(&id),
        icon: Icon::Album,
    };
    card.draw(s, p, size)
        .on_press(move |s: &mut State, tx: &mut Tx| s.go_to(Route::Album(id), tx))
}

pub(crate) fn actions(p: &Palette, album: AlbumId) -> [El; 2] {
    [
        icon_button(p.soft, "rename-album", Icon::Edit, say!("albums.rename"))
            .on_press(move |s: &mut State, tx: &mut Tx| dialogs::rename_album(s, album, tx)),
        icon_button(p.soft, "delete-album", Icon::Trash, say!("albums.delete"))
            .on_press(move |s: &mut State| s.dialog = Some(Dialog::DeleteAlbum(album))),
    ]
}

pub(crate) fn remove_items(s: &mut State, album: AlbumId, items: Vec<ItemId>) {
    s.selection.clear();
    s.ask(Request::RemoveFromAlbum { album, items }, |_, _, _| {});
}
