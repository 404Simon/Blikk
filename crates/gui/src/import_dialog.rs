use std::path::{Path, PathBuf};

use blikk_core::import::{AlbumChoice, Folder, ShotId};
use blikk_core::item::{Album, LibraryId, LocalTime};
use blikk_core::protocol::{Copy, Request, Response};
use rune::{El, FileDialogOptions, ScrollSpec, TextEdit, Tx, col, el, row, text};

use crate::days::date_time;
use crate::dialogs::{Dialog, entry};
use crate::icons::Icon;
use crate::problems::words;
use crate::state::{Route, State};
use crate::texts::{say, say_count};
use crate::theme::{self, Palette, RADIUS};
use crate::widgets::{Look, answers, dialog, field, pressable};

const ALBUM: &str = "import-album";
const MARK: f32 = 18.0;
const INDENT: f32 = 28.0;
const CHOICES: f32 = 200.0;

pub(crate) struct ImportForm {
    id: u64,
    choice: u64,
    shots: Vec<ShotId>,
    first: LocalTime,
    library: LibraryId,
    folder: Option<Folder>,
    has_album: bool,
    album: TextEdit,
}

impl ImportForm {
    fn album(&self, albums: &[Album]) -> Option<AlbumChoice> {
        let name = self.album.text.trim();
        if !self.has_album || name.is_empty() {
            return None;
        }
        Some(named(albums, name).map_or_else(
            || AlbumChoice::New(name.to_owned()),
            |album| AlbumChoice::Existing(album.id),
        ))
    }

    fn is_ready(&self) -> bool {
        !self.has_album || !self.album.text.trim().is_empty()
    }
}

fn named<'a>(albums: &'a [Album], name: &str) -> Option<&'a Album> {
    let name = name.to_lowercase();
    albums
        .iter()
        .find(|album| album.name.to_lowercase() == name)
}

fn form(s: &mut State) -> Option<&mut ImportForm> {
    match &mut s.dialog {
        Some(Dialog::Import(form)) => Some(form),
        _ => None,
    }
}

fn form_choosing(s: &mut State, choice: u64) -> Option<&mut ImportForm> {
    form(s).filter(|form| form.choice == choice)
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let Some(library) = s.importing.import.as_ref().map(|import| import.library) else {
        return;
    };
    let shots = s.importing.selection.in_order(&s.importing.shown);
    let first = s.importing.shown.iter();
    let first = first
        .filter(|shot| s.importing.selection.contains(shot.id))
        .map(|shot| shot.taken)
        .next();
    let Some(first) = first else {
        return;
    };
    let id = s.importing.next_choice();
    s.dialog = Some(Dialog::Import(Box::new(ImportForm {
        id,
        choice: id,
        shots,
        first,
        library,
        folder: None,
        has_album: false,
        album: TextEdit::new(""),
    })));
    tx.focus_when_shown("confirm", false);
}

fn pick_folder(s: &mut State) {
    let choice = s.importing.next_choice();
    let Some(form) = form(s) else {
        return;
    };
    form.choice = choice;
    let (id, library) = (form.id, form.library);
    s.ask(Request::Locate(library), move |s, response, tx| {
        let (Response::Located(root), Some(form)) = (response, form_choosing(s, choice)) else {
            return;
        };
        let chosen = form.folder.as_ref().map(|folder| root.join(folder.path()));
        let options = FileDialogOptions {
            title: say!("import.folder_choose").to_owned(),
            directory: Some(chosen.unwrap_or(root)),
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, move |s: &mut State, answer, tx| match answer {
            Ok(Some(folder)) => choose_folder(s, id, folder),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!("no folder window: {error}");
                s.toast(say!("problem.folder_window"), tx);
            }
        });
    });
}

fn choose_folder(s: &mut State, id: u64, folder: PathBuf) {
    let choice = s.importing.next_choice();
    let Some(form) = form(s).filter(|form| form.id == id) else {
        return;
    };
    form.choice = choice;
    let library = form.library;
    let request = Request::ChooseFolder { library, folder };
    s.ask(request, move |s, response, _| {
        if let (Response::FolderChosen(folder), Some(form)) = (response, form_choosing(s, choice)) {
            form.folder = Some(folder);
        }
    });
}

pub(crate) fn view(s: &State, p: &Palette, form: &ImportForm, height: f32) -> El {
    let library = s.library(form.library).map_or("", |library| &library.name);
    let day = date_time(form.first).strftime("%Y/%Y-%m-%d");
    let by_day = option(
        p,
        "by-day",
        "radio",
        say!("import.folder_by_day"),
        &say!("import.folder_by_day_note", folder = day),
        form.folder.is_none(),
    )
    .on_press(|s: &mut State| {
        let choice = s.importing.next_choice();
        if let Some(form) = self::form(s) {
            form.choice = choice;
            form.folder = None;
        }
    });
    let chosen = form.folder.as_ref().map(|folder| {
        let place = Path::new(library).join(folder.path());
        say!("import.folder_chosen", folder = place.display())
    });
    let one = option(
        p,
        "one-folder",
        "radio",
        say!("import.folder_one"),
        chosen
            .as_deref()
            .unwrap_or_else(|| say!("import.folder_one_note")),
        form.folder.is_some(),
    )
    .on_press(pick_folder);
    let to_album = option(
        p,
        "to-album",
        "checkbox",
        say!("import.album_too"),
        say!("import.album_note"),
        form.has_album,
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        if let Some(form) = self::form(s) {
            form.has_album = !form.has_album;
            if form.has_album {
                tx.focus_when_shown(ALBUM, false);
            }
        }
    });
    let album = form.has_album.then(|| album_choice(s, p, form));
    let source = s.importing.source().map_or("", |source| &source.name);
    let content = col()
        .key("import-form")
        .w_full()
        .shrink()
        .min_h(0.0)
        .gap(4.0)
        .scroll(ScrollSpec::default())
        .child(
            text(say!("import.where", library = library))
                .font(theme::BODY)
                .color(p.soft)
                .wrap()
                .pb(4.0),
        )
        .child(
            col()
                .w_full()
                .gap(4.0)
                .role("radiogroup")
                .label(say!("import.folder"))
                .child(by_day)
                .child(one),
        )
        .child(el().key("divider").w_full().h(1.0).my(8.0).fill(p.line))
        .child(to_album)
        .children(album)
        .child(
            text(say!("import.promise", device = source))
                .key("promise")
                .font(theme::SMALL)
                .color(p.soft)
                .wrap()
                .pt(8.0),
        );
    let title = say_count!("import.items", form.shots.len());
    let content = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .gap(16.0)
        .child(content)
        .child(answers(
            p,
            say!("import.action"),
            Look::Primary,
            form.is_ready(),
            start,
        ));
    dialog(p, &title, height, content)
}

fn start(s: &mut State, _: &mut Tx) {
    let Some(Dialog::Import(form)) = s.dialog.take() else {
        return;
    };
    let album = form.album(&s.albums);
    let request = Request::Copy(Copy {
        shots: form.shots.clone(),
        folder: form.folder.clone(),
        album,
    });
    let listing = s.importing.listing;
    s.link.send(request, move |s, answer, tx| {
        let Err(error) = answer else {
            return;
        };
        s.toast(words(&error), tx);
        let importing = &s.importing;
        let is_still_wanted = importing.listing == listing
            && importing.selection.in_order(&importing.shown) == form.shots;
        if s.route == Route::Import && is_still_wanted && s.dialog.is_none() {
            s.dialog = Some(Dialog::Import(form));
            tx.focus_when_shown("confirm", false);
        }
    });
}

fn option(p: &Palette, key: &str, role: &'static str, label: &str, note: &str, is_on: bool) -> El {
    let radius = if role == "radio" { MARK / 2.0 } else { 5.0 };
    let mark = el()
        .size(MARK, MARK)
        .center()
        .radius(radius)
        .border(1.5, if is_on { p.accent } else { p.soft })
        .fill(if is_on { p.accent } else { p.popup })
        .children(is_on.then(|| Icon::Check.draw(12.0).color(p.on_accent)));
    pressable(row().key(key), role, label)
        .checked(is_on)
        .w_full()
        .py(8.0)
        .px(8.0)
        .gap(INDENT - MARK)
        .items_start()
        .radius(RADIUS)
        .hover_fill(p.hover)
        .child(mark)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(label).font(theme::BODY_STRONG).color(p.ink).wrap())
                .child(text(note).font(theme::SMALL).color(p.soft).wrap()),
        )
}

fn album_choice(s: &State, p: &Palette, form: &ImportForm) -> El {
    let hint = match form.album(&s.albums) {
        Some(AlbumChoice::Existing(_)) => say!("import.album_existing"),
        Some(AlbumChoice::New(_)) => say!("import.album_new"),
        None => say!("import.album_none"),
    };
    let input = field(p, &form.album, ALBUM, say!("import.album_name"))
        .on_edit_opt(|s: &mut State| self::form(s).map(|form| &mut form.album));
    let typed = form.album.text.trim().to_lowercase();
    let albums = s.albums.iter();
    let albums = albums
        .filter(|album| album.name.to_lowercase().contains(&typed))
        .map(|album| {
            let name = album.name.clone();
            let key = format!("import-into-{}", album.id.0);
            entry(p, key, Icon::Album, &album.name, None).on_press(move |s: &mut State| {
                if let Some(form) = self::form(s) {
                    form.album = TextEdit::new(&name);
                }
            })
        });
    col()
        .key("album-choice")
        .w_full()
        .pl(INDENT + 8.0)
        .pb(8.0)
        .gap(6.0)
        .child(input)
        .child(
            text(hint)
                .role("status")
                .font(theme::SMALL)
                .color(p.soft)
                .wrap(),
        )
        .child(
            col()
                .key("import-albums")
                .w_full()
                .max_h(CHOICES)
                .scroll(ScrollSpec::default())
                .children(albums),
        )
}
