use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use rune::{El, Tx, col, row, text};

use crate::state::State;
use crate::theme::{self, Palette};
use crate::widgets::{Look, button};

const WIDTH: f32 = 420.0;
const PICTURES: &str = "XDG_PICTURES_DIR=";

pub(crate) fn view(s: &State, p: &Palette, width: f32, height: f32) -> El {
    let suggested = s.pictures_folder.clone();
    let has_suggestion = suggested.is_some();
    let suggestion = suggested.map(|folder| {
        let label = format!("Use {}", short(&folder));
        button(p, "use-pictures", &label, Look::Primary)
            .on_press(move |s: &mut State| s.add_library(&folder))
    });
    let (label, look) = if has_suggestion {
        ("Choose another folder", Look::Quiet)
    } else {
        ("Choose a folder", Look::Primary)
    };
    col()
        .size(width, height)
        .padding(32.0)
        .center()
        .child(
            col()
                .w(WIDTH)
                .max_w_full()
                .gap(12.0)
                .child(
                    text("Where are your photos?")
                        .role("heading")
                        .font(theme::DISPLAY)
                        .color(p.ink)
                        .wrap(),
                )
                .child(
                    text("Blikk shows the photos and videos of a folder by date and keeps up as new ones arrive. Your files stay as they are.")
                        .font(theme::BODY)
                        .color(p.soft)
                        .wrap(),
                )
                .child(
                    row()
                        .flex_wrap()
                        .gap(8.0)
                        .pt(12.0)
                        .children(suggestion)
                        .child(
                            button(p, "choose-folder", label, look)
                                .on_press(|_: &mut State, tx: &mut Tx| State::choose_library(tx, None)),
                        ),
                ),
        )
}

fn home() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

fn short(folder: &Path) -> String {
    home()
        .and_then(|home| folder.strip_prefix(home).ok().map(Path::to_owned))
        .map_or_else(
            || folder.display().to_string(),
            |folder| format!("~/{}", folder.display()),
        )
}

pub(crate) fn pictures_folder() -> Option<PathBuf> {
    let home = home()?;
    let config = env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let folders = fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let folder = folders
        .lines()
        .find_map(|line| line.trim().strip_prefix(PICTURES))
        .map(|folder| folder.trim_matches('"'))
        .map_or_else(
            || home.join("Pictures"),
            |folder| {
                folder
                    .strip_prefix("$HOME/")
                    .map_or_else(|| PathBuf::from(folder), |folder| home.join(folder))
            },
        );
    (folder.is_dir() && folder != home).then_some(folder)
}
