use blikk_core::item::{AlbumId, ItemId, LibraryId};
use blikk_core::protocol::{Request, Response};
use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};

use crate::folder_dialog::{self, FolderForm};
use crate::icons::Icon;
use crate::import_dialog::{self, ImportForm};
use crate::state::{Route, State};
use crate::texts::{say, say_count};
use crate::theme::{self, CONTROL, ICON, Palette, RADIUS};
use crate::widgets::{Look, answers, dialog, field, pressable};

const FIELD: &str = "dialog-field";

pub(crate) enum Dialog {
    Name { what: Naming, edit: Box<TextEdit> },
    ChooseAlbum(Vec<ItemId>),
    DeleteAlbum(AlbumId),
    ForgetLibrary(LibraryId),
    ChooseLibrary,
    Folders(Box<FolderForm>),
    Import(Box<ImportForm>),
}

#[derive(Clone)]
pub(crate) enum Naming {
    NewAlbum(Vec<ItemId>),
    Album(AlbumId),
    Library(LibraryId),
}

fn ask_name(s: &mut State, what: Naming, name: &str, tx: &mut Tx) {
    s.dialog = Some(Dialog::Name {
        what,
        edit: Box::new(TextEdit::new(name)),
    });
    tx.focus_when_shown(FIELD, false);
}

pub(crate) fn name_album(s: &mut State, items: Vec<ItemId>, tx: &mut Tx) {
    ask_name(s, Naming::NewAlbum(items), "", tx);
}

pub(crate) fn rename_album(s: &mut State, album: AlbumId, tx: &mut Tx) {
    if let Some(name) = s.album(album).map(|album| album.name.clone()) {
        ask_name(s, Naming::Album(album), &name, tx);
    }
}

pub(crate) fn rename_library(s: &mut State, library: LibraryId, tx: &mut Tx) {
    if let Some(name) = s.library(library).map(|library| library.name.clone()) {
        ask_name(s, Naming::Library(library), &name, tx);
    }
}

pub(crate) fn choose_album(s: &mut State, items: Vec<ItemId>, tx: &mut Tx) {
    if s.albums.is_empty() {
        name_album(s, items, tx);
    } else {
        s.dialog = Some(Dialog::ChooseAlbum(items));
    }
}

pub(crate) fn view(s: &State, p: &Palette, open: &Dialog, height: f32) -> El {
    match open {
        Dialog::Name { what, edit } => {
            let (title, confirm) = match what {
                Naming::NewAlbum(_) => (say!("albums.new"), say!("dialog.create")),
                Naming::Album(_) => (say!("albums.rename"), say!("dialog.rename")),
                Naming::Library(_) => (say!("libraries.rename_title"), say!("dialog.rename")),
            };
            let is_ready = !edit.text.trim().is_empty();
            let content =
                col()
                    .w_full()
                    .gap(20.0)
                    .child(field(p, edit, FIELD, say!("dialog.name")).on_edit_opt(
                        |s: &mut State| match &mut s.dialog {
                            Some(Dialog::Name { edit, .. }) => Some(edit),
                            _ => None,
                        },
                    ))
                    .child(answers(p, confirm, Look::Primary, is_ready, save_name));
            dialog(p, title, height, content)
        }
        Dialog::ChooseAlbum(items) => choose_view(s, p, items, height),
        Dialog::ChooseLibrary => choose_library_view(s, p, height),
        Dialog::Folders(form) => folder_dialog::view(s, p, form, height),
        Dialog::Import(form) => import_dialog::view(s, p, form, height),
        Dialog::DeleteAlbum(album) => {
            let album = *album;
            let name = s.album(album).map_or("", |album| album.name.as_str());
            let note = say!("albums.delete_note");
            confirm_view(
                p,
                &say!("albums.delete_question", album = name),
                note,
                say!("dialog.delete"),
                height,
                {
                    move |s, _| {
                        s.dialog = None;
                        s.ask(Request::DeleteAlbum(album), |_, _, _| {});
                    }
                },
            )
        }
        Dialog::ForgetLibrary(library) => {
            let library = *library;
            let name = s
                .library(library)
                .map_or("", |library| library.name.as_str());
            let note = say!("libraries.remove_note");
            confirm_view(
                p,
                &say!("libraries.remove_question", library = name),
                note,
                say!("dialog.remove"),
                height,
                {
                    move |s, _| {
                        s.dialog = None;
                        s.ask(Request::ForgetLibrary(library), |_, _, _| {});
                    }
                },
            )
        }
    }
}

fn confirm_view(
    p: &Palette,
    title: &str,
    note: &str,
    confirm: &str,
    height: f32,
    act: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let content = col()
        .w_full()
        .gap(20.0)
        .child(text(note).font(theme::BODY).color(p.soft).wrap())
        .child(answers(p, confirm, Look::Danger, true, act));
    dialog(p, title, height, content)
}

fn save_name(s: &mut State, _: &mut Tx) {
    let Some(Dialog::Name { what, edit }) = s.dialog.take() else {
        return;
    };
    let name = edit.text.trim().to_owned();
    match what {
        Naming::NewAlbum(items) => {
            s.selection.clear();
            let message = added_to(&name);
            let route = s.route;
            let request = Request::CreateAlbum { name, items };
            s.ask(request, move |s, response, tx| {
                let has_moved_on = s.route != route || s.viewer.is_some() || s.dialog.is_some();
                if let Response::AlbumCreated(album) = response
                    && !has_moved_on
                {
                    s.go_to(Route::Album(album), tx);
                } else {
                    s.toast(message, tx);
                }
            });
        }
        Naming::Album(album) => s.ask(Request::RenameAlbum { album, name }, |_, _, _| {}),
        Naming::Library(library) => {
            s.ask(Request::RenameLibrary { library, name }, |_, _, _| {});
        }
    }
}

fn added_to(album: &str) -> String {
    say!("albums.added", album = album)
}

pub(crate) fn entry(p: &Palette, key: String, icon: Icon, name: &str, note: Option<String>) -> El {
    pressable(row().key(key), "button", name)
        .w_full()
        .h(CONTROL + 4.0)
        .px(8.0)
        .gap(10.0)
        .items_center()
        .radius(RADIUS)
        .hover_fill(p.hover)
        .child(icon.draw(ICON).color(p.soft))
        .child(
            text(name)
                .font(theme::BODY_STRONG)
                .color(p.ink)
                .truncate()
                .grow(1.0),
        )
        .children(note.map(|note| text(note).font(theme::SMALL).color(p.soft)))
}

fn choose_library_view(s: &State, p: &Palette, height: f32) -> El {
    let Some(source) = s.importing.source() else {
        return dialog(p, say!("import.into_title"), height, col());
    };
    let libraries = s.import_targets(&source.device).into_iter().map(|library| {
        let (id, source) = (library.id, source.clone());
        let key = format!("into-{}", id.0);
        entry(p, key, Icon::Folder, &library.name, None).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.dialog = None;
                s.import_into(source.clone(), id, tx);
            },
        )
    });
    let content = col()
        .key("library-choices")
        .w_full()
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .children(libraries);
    dialog(p, say!("import.into_title"), height, content)
}

fn choose_view(s: &State, p: &Palette, items: &[ItemId], height: f32) -> El {
    let new = items.to_vec();
    let new = entry(
        p,
        "choose-new".to_owned(),
        Icon::Plus,
        say!("albums.new"),
        None,
    )
    .on_press(move |s: &mut State, tx: &mut Tx| name_album(s, new.clone(), tx));
    let albums = s.albums.iter().map(|album| {
        let (id, name, items) = (album.id, album.name.clone(), items.to_vec());
        let count = say_count!("items", album.items.len());
        entry(
            p,
            format!("choose-{}", id.0),
            Icon::Album,
            &album.name,
            Some(count),
        )
        .on_press(move |s: &mut State| {
            s.dialog = None;
            s.selection.clear();
            let request = Request::AddToAlbum {
                album: id,
                items: items.clone(),
            };
            let message = added_to(&name);
            s.ask(request, |s, _, tx| s.toast(message, tx));
        })
    });
    let content = col()
        .key("album-choices")
        .w_full()
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(new)
        .children(albums);
    dialog(p, say!("albums.add"), height, content)
}
