#![forbid(unsafe_code)]

mod albums;
mod camera;
mod cards;
mod connect_page;
mod days;
mod dialogs;
mod drives;
mod folder_dialog;
mod folders;
mod grid;
mod icons;
mod import_dialog;
mod import_page;
mod importing;
mod keys;
mod layout;
mod link;
mod numbers;
mod photos;
mod pictures;
mod preferences;
mod problems;
mod scroll;
mod scrubber;
mod selection;
mod settings;
mod shell;
mod sidebar;
mod state;
mod texts;
mod theme;
mod viewer;
mod welcome;
mod widgets;

#[cfg(test)]
mod tests;

use std::env;
use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::thread;

use blikk_core::paths::Paths;
use blikk_core::protocol::VERSION;
use rune::prefs::Prefs;
use rune::{App, AppSpec};

use link::Link;
use preferences::Preferences;
use state::State;

const APP_ID: &str = "blikk";
const SERVICE: &str = "blikk";
const FIGTREE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/figtree.ttf"));
const SIZE: (f32, f32) = (1360.0, 860.0);
const MIN_SIZE: (f32, f32) = (640.0, 480.0);

fn main() -> Result<(), Box<dyn Error>> {
    if !rune::single_instance(APP_ID) {
        return Ok(());
    }
    let paths = Paths::find()?;
    blikk_log::to_file(&paths.app_log());
    tracing::info!("blikk-desktop {VERSION} starts");
    log_drawing_problems();
    let app = app(paths.clone(), Preferences::new(Prefs::open(APP_ID)));
    link::follow(paths, service()?, app.handle());
    app.run();
    tracing::info!("blikk-desktop stops");
    Ok(())
}

fn log_drawing_problems() {
    let (problems, reported) = channel();
    rune::on_diagnostic(move |problem| drop(problems.send(problem.clone())));
    thread::spawn(move || {
        for problem in reported {
            tracing::warn!(
                "{} {}: {}",
                problem.subsystem(),
                problem.code(),
                problem.message()
            );
        }
    });
}

fn service() -> std::io::Result<PathBuf> {
    Ok(env::current_exe()?.with_file_name(SERVICE))
}

fn app(paths: Paths, preferences: Preferences) -> App<State> {
    texts::speak(preferences.language());
    texts::name_menus();
    let mut spec = AppSpec::without_init("Blikk", SIZE, shell::view);
    spec.min_size = Some(MIN_SIZE);
    spec.fonts = &[FIGTREE];
    spec.families = ("Figtree", "ui-monospace");
    spec.poll = Some(State::poll);
    spec.setup = Some(State::equip);
    let app = App::new(spec);
    let link = Link::new(app.handle());
    app.init(move || State::new(link, preferences, paths, SIZE))
        .app_id(APP_ID)
        .on_key_capture(keys::capture)
}
