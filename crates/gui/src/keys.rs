use rune::{Key, KeyEvent, Mods, Tx};

use crate::layout::RowStep;
use crate::photos::{item_key, item_of_key};
use crate::state::{Route, State};

const ZOOM_STEP: f32 = 1.5;

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "keys without a meaning here are left to the rest of the app"
)]
pub(crate) fn capture(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.dialog.is_some() || tx.text_focused() || !s.is_loaded {
        return false;
    }
    if s.viewer.is_some() {
        return in_viewer(s, event, tx);
    }
    if event.is_command('b') {
        s.toggle_sidebar(tx);
        return true;
    }
    if s.route == Route::Import {
        return in_import(s, event);
    }
    if s.shown.is_empty() {
        return false;
    }
    if event.is_command('a') {
        s.selection.clear();
        s.selection.toggle_all(&s.shown);
        return true;
    }
    if event.mods != Mods::default() {
        return false;
    }
    match &event.key {
        Key::Escape if !s.selection.is_empty() => {
            s.selection.clear();
            true
        }
        Key::Left => move_focus(s, tx, |s, index| s.shown.get(index.checked_sub(1)?)),
        Key::Right => move_focus(s, tx, |s, index| s.shown.get(index + 1)),
        Key::Up => move_focus(s, tx, |s, index| {
            s.item_beside(s.shown.get(index)?.id, RowStep::Up)
        }),
        Key::Down => move_focus(s, tx, |s, index| {
            s.item_beside(s.shown.get(index)?.id, RowStep::Down)
        }),
        _ => false,
    }
}

fn in_import(s: &mut State, event: &KeyEvent) -> bool {
    if event.is_command('a') {
        s.select_missing_shots();
        return true;
    }
    let clears = event.key == Key::Escape && !s.importing.selection.is_empty();
    if clears {
        s.importing.selection.clear();
    }
    clears
}

fn move_focus(
    s: &State,
    tx: &mut Tx,
    next: impl FnOnce(&State, usize) -> Option<&blikk_core::item::Item>,
) -> bool {
    let focused = match tx.focused() {
        Some(key) => match item_of_key(key) {
            Some(item) => s.position(item),
            None => return false,
        },
        None => None,
    };
    let next = match focused {
        Some(index) => next(s, index),
        None => s.first_in_view(),
    };
    if let Some(item) = next {
        tx.focus_and_reveal(item_key(item.id), true);
    }
    true
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "keys without a meaning here are left to the rest of the app"
)]
fn in_viewer(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods.ctrl || event.mods.alt {
        return false;
    }
    let is_on_slider = matches!(tx.focused(), Some("seek" | "volume"));
    match &event.key {
        Key::Escape => s.close_viewer(tx),
        Key::Left | Key::Right if is_on_slider => return false,
        Key::Left => {
            s.view_beside(-1, tx);
        }
        Key::Right => {
            s.view_beside(1, tx);
        }
        Key::Text(letter) => return viewer_letter(s, letter, tx),
        _ => return false,
    }
    true
}

fn viewer_letter(s: &mut State, letter: &str, tx: &mut Tx) -> bool {
    let centre = [0.0, 0.0];
    match letter {
        "+" | "=" => s.zoom(|camera, frame| camera.zoom_by(ZOOM_STEP, centre, frame), tx),
        "-" => s.zoom(
            |camera, frame| camera.zoom_by(1.0 / ZOOM_STEP, centre, frame),
            tx,
        ),
        "0" => s.zoom(|camera, frame| camera.zoom_to(1.0, centre, frame), tx),
        "f" => tx.toggle_full_screen(),
        "i" => s.toggle_info(),
        " " | "m" | "," | "." => {
            let Some(viewer) = &mut s.viewer else {
                return false;
            };
            match letter {
                " " => viewer.toggle_playing(),
                "m" => viewer.toggle_sound(),
                "," => drop(viewer.seek_by(-1.0)),
                _ => drop(viewer.seek_by(1.0)),
            }
        }
        _ => return false,
    }
    true
}
