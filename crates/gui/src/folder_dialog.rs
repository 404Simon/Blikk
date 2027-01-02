use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use blikk_core::import::{Device, Stage};
use blikk_core::protocol::{Request, Response};
use blikk_core::scanned::Scanned;
use rune::{El, ScrollSpec, Tx, col, el, row, text};

use crate::dialogs::Dialog;
use crate::icons::Icon;
use crate::problems::words;
use crate::state::State;
use crate::texts::say;
use crate::theme::{self, Palette, RADIUS, SMALL_ICON};
use crate::widgets::{Look, answers, button, dialog, icon_button, pressable, tick};

const ROW: f32 = 32.0;
const STEP: f32 = 20.0;
const ARROW: f32 = 24.0;
const MOST_STEPS: u16 = 6;

pub(crate) struct FolderForm {
    id: u64,
    scanned: Scanned,
    known: BTreeMap<PathBuf, Vec<PathBuf>>,
    open: BTreeSet<PathBuf>,
}

impl FolderForm {
    fn is_gone(&self, folder: &Path) -> bool {
        folder.ancestors().any(|folder| {
            let around = folder.parent().and_then(|parent| self.known.get(parent));
            around.is_some_and(|known| !known.iter().any(|known| known == folder))
        })
    }

    fn has_exceptions(&self, folder: &Path) -> bool {
        let mut exceptions = self.scanned.exceptions(folder);
        exceptions.any(|exception| !self.is_gone(exception))
    }
}

fn form(s: &mut State) -> Option<&mut FolderForm> {
    match &mut s.dialog {
        Some(Dialog::Folders(form)) => Some(form),
        _ => None,
    }
}

pub(crate) fn can_open(s: &State) -> bool {
    s.importing.opening.is_none()
        && s.importing.import.as_ref().is_some_and(|import| {
            import.stage == Stage::Ready
                && import.copying.is_none()
                && !matches!(import.source.device, Device::Iphone { .. })
        })
}

pub(crate) fn opener(p: &Palette, key: &str, is_narrow: bool) -> El {
    let label = say!("folders.choose");
    if is_narrow {
        icon_button(p.soft, key, Icon::Folder, label)
    } else {
        button(p, key, label, Look::Quiet)
    }
    .on_press(open)
}

fn open(s: &mut State, tx: &mut Tx) {
    let Some(import) = &s.importing.import else {
        return;
    };
    let scanned = import.scanned.clone();
    s.dialog = Some(Dialog::Folders(Box::new(FolderForm {
        id: s.importing.next_choice(),
        scanned,
        known: BTreeMap::new(),
        open: BTreeSet::new(),
    })));
    unfold(s, PathBuf::new());
    tx.focus_when_shown("confirm", false);
}

fn unfold(s: &mut State, folder: PathBuf) {
    let Some(form) = form(s) else {
        return;
    };
    let is_new = form.open.insert(folder.clone());
    if !is_new || form.known.contains_key(&folder) {
        return;
    }
    let id = form.id;
    let request = Request::Folders(folder.clone());
    s.link.send(request, move |s, answer, tx| {
        let Some(form) = self::form(s).filter(|form| form.id == id) else {
            return;
        };
        match answer {
            Ok(Response::Folders(mut folders)) => {
                folders.sort_by_cached_key(|folder| name_of(folder).to_lowercase());
                form.known.insert(folder, folders.clone());
                folders.retain(|folder| form.has_exceptions(folder));
                for folder in folders {
                    unfold(s, folder);
                }
            }
            Ok(_) => {}
            Err(problem) => {
                form.open.remove(&folder);
                if folder.as_os_str().is_empty() {
                    s.dialog = None;
                }
                s.toast(words(&problem), tx);
            }
        }
    });
}

fn name_of(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn key(what: &str, folder: &Path) -> String {
    let folder = folder.as_os_str().as_bytes().escape_ascii();
    format!("{what}-{folder}")
}

pub(crate) fn view(s: &State, p: &Palette, form: &FolderForm, height: f32) -> El {
    let device = s.importing.source().map_or("", |source| &source.name);
    let mut rows = Vec::new();
    add_rows(p, form, Path::new(""), 0, &mut rows);
    let note = say!("folders.note", device = device);
    let content = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .gap(14.0)
        .child(text(note).font(theme::BODY).color(p.soft).wrap())
        .child(
            col()
                .key("folders")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .children(rows),
        )
        .child(answers(
            p,
            say!("folders.search"),
            Look::Primary,
            !form.scanned.is_empty(),
            confirm,
        ));
    dialog(p, say!("folders.title"), height, content)
}

fn add_rows(p: &Palette, form: &FolderForm, folder: &Path, depth: u16, rows: &mut Vec<El>) {
    rows.push(folder_row(p, form, folder, depth));
    if !form.open.contains(folder) {
        return;
    }
    let Some(known) = form.known.get(folder) else {
        rows.push(
            text(say!("folders.loading"))
                .key(key("loading", folder))
                .role("status")
                .font(theme::SMALL)
                .color(p.soft)
                .pl(indent(depth + 1) + ARROW + 8.0)
                .py(6.0),
        );
        return;
    };
    for inner in known {
        add_rows(p, form, inner, depth + 1, rows);
    }
}

fn indent(depth: u16) -> f32 {
    f32::from(depth.min(MOST_STEPS)) * STEP
}

fn folder_row(p: &Palette, form: &FolderForm, folder: &Path, depth: u16) -> El {
    let is_root = folder.as_os_str().is_empty();
    let name = if is_root {
        say!("folders.all").to_owned()
    } else {
        name_of(folder)
    };
    let is_included = form.scanned.includes(folder);
    let has_exceptions = form.has_exceptions(folder);
    let mark = if has_exceptions {
        Some(Icon::Minus)
    } else {
        is_included.then_some(Icon::Check)
    };
    let choice = pressable(row().key(key("folder", folder)), "checkbox", name.as_str());
    let choice = if has_exceptions {
        choice.checked_mixed()
    } else {
        choice.checked(is_included)
    };
    let chosen = folder.to_owned();
    let choice = choice
        .grow(1.0)
        .min_w(0.0)
        .h(ROW)
        .px(8.0)
        .gap(10.0)
        .items_center()
        .radius(RADIUS)
        .hover_fill(p.hover)
        .child(tick(p, 5.0, mark))
        .child(
            text(name.as_str())
                .font(theme::BODY)
                .color(p.ink)
                .truncate(),
        )
        .on_press(move |s: &mut State| {
            if let Some(form) = self::form(s) {
                form.scanned.set(&chosen, has_exceptions || !is_included);
            }
        });
    let is_leaf = form.known.get(folder).is_some_and(Vec::is_empty);
    let arrow = if is_root || is_leaf {
        el().w(if is_root { 0.0 } else { ARROW })
    } else {
        arrow(p, form.open.contains(folder), &name, folder)
    };
    row()
        .w_full()
        .pl(indent(depth.saturating_sub(1)))
        .items_center()
        .child(arrow)
        .child(choice)
}

fn arrow(p: &Palette, is_open: bool, name: &str, folder: &Path) -> El {
    let icon = if is_open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    let label = say!("folders.inside", folder = name);
    let folder = folder.to_owned();
    pressable(el().key(key("unfold", &folder)), "button", label)
        .expanded(is_open)
        .size(ARROW, ROW)
        .center()
        .radius(RADIUS)
        .hover_fill(p.hover)
        .child(icon.draw(SMALL_ICON).color(p.soft))
        .on_press(move |s: &mut State| {
            if !form(s).is_some_and(|form| form.open.remove(&folder)) {
                unfold(s, folder.clone());
            }
        })
}

fn confirm(s: &mut State, _: &mut Tx) {
    let Some(Dialog::Folders(form)) = s.dialog.take() else {
        return;
    };
    let import = s.importing.import.as_ref();
    if import.is_some_and(|import| import.scanned != form.scanned) {
        s.ask(Request::Scan(form.scanned), |_, _, _| {});
    }
}
