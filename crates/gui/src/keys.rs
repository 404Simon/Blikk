use blikk_core::import::{Shot, ShotId};
use blikk_core::item::Item;
use rune::{Key, KeyEvent, Mods, Tx};

use crate::grid::{CHECK_KEY, DAY_KEY, Tiled};
use crate::layout::{Layout, RowStep};
use crate::state::{Route, State};
use crate::viewer::Target;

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
        return in_import(s, event, tx);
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
        key => move_focus::<Item>(s, key, tx),
    }
}

fn focused_shot(tx: &Tx) -> Option<ShotId> {
    let number = tx.focused()?.strip_prefix(Shot::KEY)?;
    number.parse().ok().map(ShotId)
}

fn in_import(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.is_command('a') {
        s.select_missing_shots();
        return true;
    }
    if event.mods != Mods::default() {
        return false;
    }
    if event.key == Key::Enter
        && let Some(shot) = focused_shot(tx)
    {
        s.open_viewer(Target::Shot(shot), tx);
        return true;
    }
    if event.key == Key::Escape && !s.importing.selection.is_empty() {
        s.importing.selection.clear();
        return true;
    }
    move_focus::<Shot>(s, &event.key, tx)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "keys without a meaning here are left to the rest of the app"
)]
fn move_focus<T: Tiled>(s: &State, key: &Key, tx: &mut Tx) -> bool {
    let step: fn(&Layout, usize) -> Option<usize> = match key {
        Key::Left => |_, index| index.checked_sub(1),
        Key::Right => |_, index| index.checked_add(1),
        Key::Up => |layout, index| layout.item_beside(index, RowStep::Up),
        Key::Down => |layout, index| layout.item_beside(index, RowStep::Down),
        _ => return false,
    };
    let shown = T::shown(s);
    let position = |number: &str| {
        let number = number.parse::<i64>().ok()?;
        shown.iter().position(|item| T::number(item.id()) == number)
    };
    let next = match tx.focused() {
        Some(focused) => {
            let tile = focused
                .strip_prefix(T::KEY)
                .or_else(|| focused.strip_prefix(CHECK_KEY));
            if let Some(tile) = tile {
                position(tile).map_or_else(|| s.first_in_view(), |index| step(&s.layout, index))
            } else if let Some(first) = focused.strip_prefix(DAY_KEY) {
                position(first)
            } else {
                return false;
            }
        }
        None => s.first_in_view(),
    };
    if let Some(item) = next.and_then(|index| shown.get(index)) {
        tx.focus_and_reveal(T::key(item.id()), true);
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
    let is_on_control = tx.focus_visible()
        && tx
            .focused_path()
            .is_some_and(|path| path.split('/').any(|key| key == "viewer"));
    match &event.key {
        Key::Escape => s.close_viewer(tx),
        Key::Left | Key::Right if is_on_slider => return false,
        Key::Left => {
            s.view_beside(-1, tx);
        }
        Key::Right => {
            s.view_beside(1, tx);
        }
        Key::Text(letter) if letter == " " && is_on_control && !is_on_slider => return false,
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
