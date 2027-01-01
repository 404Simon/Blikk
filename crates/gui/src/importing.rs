use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use blikk_core::import::{Device, Import, Shot, ShotId, ShotState, Source, Stage};
use blikk_core::item::{Library, LibraryId, Place, Presence};
use blikk_core::protocol::{Copy, Request, Response};
use rune::Tx;

use crate::dialogs::Dialog;
use crate::numbers::grouped;
use crate::pictures::{Picture, Pictures};
use crate::selection::Selection;
use crate::state::{Route, State, sentence};

const PREVIEWS_AT_ONCE: usize = 24;

#[derive(Default)]
pub(crate) struct Importing {
    pub(crate) sources: Vec<Source>,
    pub(crate) import: Option<Import>,
    pub(crate) shots: Vec<Shot>,
    pub(crate) shown: Vec<Shot>,
    pub(crate) selection: Selection<ShotId>,
    pub(crate) has_known: bool,
    pub(crate) opening: Option<Source>,
    previews: RefCell<Previews>,
}

#[derive(Default)]
struct Previews {
    listing: u64,
    asked: usize,
    known: HashMap<ShotId, Preview>,
}

enum Preview {
    Asked,
    Drawn(PathBuf),
    Failed,
}

impl Importing {
    pub(crate) fn source(&self) -> Option<&Source> {
        self.opening
            .as_ref()
            .or_else(|| self.import.as_ref().map(|import| &import.source))
    }

    pub(crate) fn count(&self, is_counted: impl Fn(&ShotState) -> bool) -> usize {
        self.shots
            .iter()
            .filter(|shot| is_counted(&shot.state))
            .count()
    }

    fn show(&mut self) {
        let has_known = self.has_known;
        let is_shown = |shot: &&Shot| has_known || shot.state.can_be_copied();
        self.shown = self.shots.iter().filter(is_shown).cloned().collect();
        self.selection.keep_shown(&self.shown);
    }

    fn set_shots(&mut self, shots: Vec<Shot>) {
        self.shots = shots;
        let previews = self.previews.get_mut();
        *previews = Previews {
            listing: previews.listing + 1,
            ..Previews::default()
        };
        self.show();
    }

    fn set_states(&mut self, states: Vec<(ShotId, ShotState)>) -> bool {
        let states: HashMap<_, _> = states.into_iter().collect();
        let mut has_moved = false;
        for shot in &mut self.shots {
            if let Some(state) = states.get(&shot.id) {
                has_moved |= shot.state.can_be_copied() != state.can_be_copied();
                shot.state.clone_from(state);
            }
        }
        let fixed = states.iter().filter(|(_, state)| !state.can_be_copied());
        self.selection.drop_all(fixed.map(|(id, _)| *id));
        self.show();
        has_moved && !self.has_known
    }
}

fn is_on(library: &Library, device: &Device) -> bool {
    match (&library.place, device) {
        (Place::Drive { volume, .. }, Device::Drive { volume: source }) => volume == source,
        (Place::Folder(_), Device::Drive { .. }) => false,
    }
}

impl State {
    pub(crate) fn import_targets(&self, device: &Device) -> Vec<&Library> {
        self.libraries
            .iter()
            .filter(|library| library.presence == Presence::Online && !is_on(library, device))
            .collect()
    }

    pub(crate) fn import_from(&mut self, source: Source, tx: &mut Tx) {
        let targets = self.import_targets(&source.device);
        let open = self.importing.import.as_ref();
        let usual = open
            .filter(|import| import.source.device == source.device)
            .map(|import| import.library)
            .or_else(|| self.preferences.import_library());
        let target = targets
            .iter()
            .find(|library| Some(library.id) == usual)
            .or_else(|| targets.first())
            .map(|library| library.id);
        match target {
            Some(library) => self.import_into(source, library, tx),
            None => self.toast("Add a folder for your photos first", tx),
        }
    }

    pub(crate) fn import_into(&mut self, source: Source, library: LibraryId, tx: &mut Tx) {
        self.preferences.set_import_library(library);
        let device = source.device.clone();
        let Device::Drive { volume } = &device;
        self.put_off.insert(volume.clone());
        self.importing.opening = Some(source);
        self.go_to(Route::Import, tx);
        let request = Request::OpenImport { device, library };
        self.link.send(request, |s, answer, tx| {
            s.importing.opening = None;
            if let Err(error) = answer {
                s.toast(sentence(&error), tx);
            }
            s.leave_closed_import(tx);
        });
    }

    fn leave_closed_import(&mut self, tx: &mut Tx) {
        let is_closed = self.importing.opening.is_none() && self.importing.import.is_none();
        if is_closed && self.route == Route::Import {
            self.go_to(Route::Photos, tx);
        }
    }

    pub(crate) fn set_import(&mut self, import: Option<Import>, tx: &mut Tx) {
        if self.route != Route::Import
            && let Some(import) = &import
        {
            let before = self.importing.import.as_ref().map(|import| &import.stage);
            if before != Some(&import.stage) {
                self.tell_how_it_ended(import.clone(), tx);
            }
        }
        self.importing.import = import;
        self.leave_closed_import(tx);
        self.follow_heading(tx);
    }

    fn tell_how_it_ended(&mut self, import: Import, tx: &mut Tx) {
        let name = import.source.name;
        match import.stage {
            Stage::Failed(reason) => {
                self.toast(format!("The import from {name} stopped: {reason}"), tx);
            }
            Stage::Closed => {
                let copied = grouped(&import.copied);
                self.toast(
                    format!("The import from {name} is done, {copied} copied"),
                    tx,
                );
            }
            Stage::Connecting | Stage::Listing { .. } | Stage::Comparing { .. } | Stage::Ready => {}
        }
    }

    pub(crate) fn set_shots(&mut self, shots: Vec<Shot>, tx: &mut Tx) {
        self.importing.set_shots(shots);
        self.dialog
            .take_if(|dialog| matches!(dialog, Dialog::Import(_)));
        self.follow_shots(tx);
    }

    pub(crate) fn set_shot_states(&mut self, states: Vec<(ShotId, ShotState)>, tx: &mut Tx) {
        if self.importing.set_states(states) {
            self.follow_shots(tx);
        }
    }

    pub(crate) fn show_known_shots(&mut self, has_known: bool, tx: &mut Tx) {
        self.importing.has_known = has_known;
        self.importing.show();
        self.follow_shots(tx);
    }

    pub(crate) fn select_new_shots(&mut self) {
        let Importing {
            selection, shots, ..
        } = &mut self.importing;
        let new: Vec<_> = shots
            .iter()
            .filter(|shot| shot.state == ShotState::New)
            .cloned()
            .collect();
        selection.clear();
        selection.toggle_all(&new);
    }

    pub(crate) fn copy_shots(&self, copy: Copy) {
        self.ask(Request::Copy(copy), |_, _, _| {});
    }

    pub(crate) fn preview(&self, shot: ShotId, height: f32) -> Picture {
        let mut previews = self.importing.previews.borrow_mut();
        match previews.known.get(&shot) {
            Some(Preview::Drawn(path)) => {
                return self.pictures.as_ref().map_or(Picture::Pending, |pictures| {
                    Pictures::preview(pictures, path, height)
                });
            }
            Some(Preview::Failed) => return Picture::Failed,
            Some(Preview::Asked) => return Picture::Pending,
            None => {}
        }
        if previews.asked < PREVIEWS_AT_ONCE {
            previews.asked += 1;
            previews.known.insert(shot, Preview::Asked);
            let listing = previews.listing;
            self.link.send(Request::Preview(shot), move |s, answer, _| {
                let previews = s.importing.previews.get_mut();
                if previews.listing != listing {
                    return;
                }
                previews.asked -= 1;
                let preview = match answer {
                    Ok(Response::Previewed(path)) => Preview::Drawn(path),
                    Ok(_) | Err(_) => Preview::Failed,
                };
                previews.known.insert(shot, preview);
            });
        }
        Picture::Pending
    }
}
