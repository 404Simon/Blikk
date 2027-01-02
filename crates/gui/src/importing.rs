use std::cell::RefCell;
use std::collections::HashMap;
use std::mem;
use std::path::PathBuf;

use blikk_core::import::{Device, Import, Shot, ShotId, ShotState, Source, Stage};
use blikk_core::item::{Library, LibraryId, Place, Presence};
use blikk_core::problem::Problem;
use blikk_core::protocol::{Request, Response};
use rune::Tx;

use crate::dialogs::Dialog;
use crate::icons::Icon;
use crate::pictures::{Picture, Pictures};
use crate::problems::words;
use crate::selection::Selection;
use crate::state::{Route, State};
use crate::texts::{number, say, say_count};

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
    pub(crate) listing: u64,
    openings: u64,
    choices: u64,
    previews: RefCell<Previews>,
}

#[derive(Default)]
struct Previews {
    asked: usize,
    has_told: bool,
    known: HashMap<ShotId, Preview>,
}

enum Preview {
    Asked,
    Drawn(PathBuf),
    Failed(Problem),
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

    pub(crate) const fn next_choice(&mut self) -> u64 {
        self.choices += 1;
        self.choices
    }

    fn show(&mut self) {
        let has_known = self.has_known;
        let is_shown = |shot: &&Shot| has_known || shot.state.can_be_copied();
        self.shown = self.shots.iter().filter(is_shown).cloned().collect();
        self.selection.keep_shown(&self.shown);
    }

    fn set_shots(&mut self, shots: Vec<Shot>) {
        self.shots = shots;
        self.listing += 1;
        self.previews = RefCell::default();
        self.selection.clear();
        self.show();
    }

    fn set_states(&mut self, states: Vec<(ShotId, ShotState)>) -> bool {
        let fixed = states.iter().filter(|(_, state)| !state.can_be_copied());
        self.selection.drop_all(fixed.map(|(id, _)| *id));
        let mut has_moved = false;
        for (id, state) in states {
            let shown = self.position(id);
            if let Some(shot) = shown.and_then(|index| self.shown.get_mut(index)) {
                shot.state.clone_from(&state);
            }
            let index = usize::try_from(id.0).ok();
            if let Some(shot) = index.and_then(|index| self.shots.get_mut(index)) {
                has_moved |= shot.state.can_be_copied() != state.can_be_copied();
                shot.state = state;
            }
        }
        let is_rearranged = has_moved && !self.has_known;
        if is_rearranged {
            self.show();
        }
        is_rearranged
    }

    pub(crate) fn lose(&mut self) -> Option<Import> {
        let open = self.import.clone();
        let mut lost = open.filter(|import| import.stage != Stage::Closed)?;
        lost.stage = Stage::Failed(Problem::Disconnected);
        lost.copying = None;
        self.sources
            .retain(|source| source.device != lost.source.device);
        Some(lost)
    }

    pub(crate) fn position(&self, shot: ShotId) -> Option<usize> {
        self.shown.binary_search_by_key(&shot, |shot| shot.id).ok()
    }

    pub(crate) fn has_no_codec_for(&self, shot: ShotId) -> bool {
        let previews = self.previews.borrow();
        matches!(
            previews.known.get(&shot),
            Some(Preview::Failed(Problem::MissingCodec))
        )
    }

    fn is_closed(&self) -> bool {
        let import = self.import.as_ref();
        self.opening.is_none() && import.is_none_or(|import| import.stage == Stage::Closed)
    }
}

pub(crate) fn with_failed(copied: String, import: &Import) -> String {
    if import.failed == 0 {
        return copied;
    }
    say_count!("import.not_copied", import.failed, outcome = copied)
}

fn is_on(library: &Library, device: &Device) -> bool {
    match (&library.place, device) {
        (Place::Drive { volume, .. }, Device::Drive { volume: source }) => volume == source,
        (Place::Folder(_), Device::Drive { .. })
        | (_, Device::Android { .. } | Device::Iphone { .. }) => false,
    }
}

pub(crate) const fn icon_of(source: &Source) -> Icon {
    match source.device {
        Device::Drive { .. } => Icon::Import,
        Device::Android { .. } | Device::Iphone { .. } => Icon::Phone,
    }
}

impl State {
    pub(crate) fn import_targets(&self, device: &Device) -> Vec<&Library> {
        self.libraries
            .iter()
            .filter(|library| library.presence == Presence::Online && !is_on(library, device))
            .collect()
    }

    pub(crate) fn set_sources(&mut self, sources: Vec<Source>, tx: &mut Tx) {
        let before = mem::replace(&mut self.importing.sources, sources);
        let arrived = self.importing.sources.iter().find(|source| {
            let is_new = before.iter().all(|known| known.device != source.device);
            is_new && self.is_waiting_for(source)
        });
        if let Some(source) = arrived.cloned() {
            self.import_from(source, tx);
        }
    }

    fn is_waiting_for(&self, source: &Source) -> bool {
        let import = self.importing.import.as_ref();
        let has_lost_it = import.is_some_and(|import| {
            matches!(import.stage, Stage::Failed(_)) && import.source.device == source.device
        });
        self.route == Route::Connect || (self.route == Route::Import && has_lost_it)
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
            None => self.toast(say!("import.needs_library"), tx),
        }
    }

    pub(crate) fn import_into(&mut self, source: Source, library: LibraryId, tx: &mut Tx) {
        self.preferences.set_import_library(library);
        let device = source.device.clone();
        if let Device::Drive { volume } = &device {
            self.put_off.insert(volume.clone());
        }
        self.importing.opening = Some(source);
        self.importing.openings += 1;
        let opening = self.importing.openings;
        self.go_to(Route::Import, tx);
        let request = Request::OpenImport { device, library };
        self.link.send(request, move |s, answer, tx| {
            if s.importing.openings != opening {
                return;
            }
            s.importing.opening = None;
            if let Err(error) = answer {
                s.toast(words(&error), tx);
            }
            s.leave_closed_import(tx);
            s.follow_heading(tx);
        });
    }

    fn leave_closed_import(&mut self, tx: &mut Tx) {
        if self.importing.is_closed() && self.route == Route::Import {
            self.go_to(Route::Photos, tx);
        }
    }

    pub(crate) fn set_import(&mut self, import: Option<Import>, tx: &mut Tx) {
        let before = self.importing.import.take().map(|import| import.stage);
        self.importing.import.clone_from(&import);
        if import.as_ref().map(|import| &import.stage) != Some(&Stage::Ready) {
            self.dialog
                .take_if(|dialog| matches!(dialog, Dialog::ChooseLibrary | Dialog::Folders(_)));
        }
        let is_in_sight = self.route == Route::Import && !self.importing.is_closed();
        if let Some(import) = import
            && !is_in_sight
            && before.as_ref() != Some(&import.stage)
        {
            self.tell_how_it_ended(&import, tx);
        }
        self.leave_closed_import(tx);
        self.follow_heading(tx);
    }

    fn tell_how_it_ended(&mut self, import: &Import, tx: &mut Tx) {
        let name = &import.source.name;
        match &import.stage {
            Stage::Failed(problem) => {
                self.toast(
                    say!("import.stopped_why", device = name, reason = words(problem)),
                    tx,
                );
            }
            Stage::Closed => {
                let copied = say!("import.copied", count = number(import.copied));
                let outcome = with_failed(copied, import);
                self.toast(say!("import.done", device = name, outcome = outcome), tx);
            }
            Stage::Connecting
            | Stage::Locked
            | Stage::Silent
            | Stage::Listing { .. }
            | Stage::Comparing { .. }
            | Stage::Ready => {}
        }
    }

    pub(crate) fn set_shots(&mut self, shots: Vec<Shot>, tx: &mut Tx) {
        self.importing.set_shots(shots);
        self.leave_shot(tx);
        self.dialog
            .take_if(|dialog| matches!(dialog, Dialog::Import(_)));
        self.follow_shots(tx);
    }

    pub(crate) fn set_shot_states(&mut self, states: Vec<(ShotId, ShotState)>, tx: &mut Tx) {
        if self.importing.set_states(states) {
            self.close_lost_viewer(tx);
            self.follow_shots(tx);
        }
    }

    pub(crate) fn show_known_shots(&mut self, has_known: bool, tx: &mut Tx) {
        self.importing.has_known = has_known;
        self.importing.show();
        self.follow_shots(tx);
    }

    pub(crate) fn select_missing_shots(&mut self) {
        let Importing {
            selection, shots, ..
        } = &mut self.importing;
        selection.clear();
        selection.toggle_all(shots);
    }

    pub(crate) fn preview(&self, shot: ShotId, height: f32) -> Picture {
        let mut previews = self.importing.previews.borrow_mut();
        match previews.known.get(&shot) {
            Some(Preview::Drawn(path)) => {
                return self.pictures.as_ref().map_or(Picture::Pending, |pictures| {
                    Pictures::preview(pictures, path, height)
                });
            }
            Some(Preview::Failed(_)) => return Picture::Failed,
            Some(Preview::Asked) => return Picture::Pending,
            None => {}
        }
        if previews.asked < PREVIEWS_AT_ONCE {
            previews.asked += 1;
            previews.known.insert(shot, Preview::Asked);
            let listing = self.importing.listing;
            self.link
                .send(Request::Preview(shot), move |s, answer, tx| {
                    if s.importing.listing != listing {
                        return;
                    }
                    let previews = s.importing.previews.get_mut();
                    previews.asked -= 1;
                    let is_missing = answer == Err(Problem::MissingCodec);
                    let preview = match answer {
                        Ok(Response::Previewed(path)) => Preview::Drawn(path),
                        Ok(_) => Preview::Failed(Problem::Unexpected),
                        Err(problem) => Preview::Failed(problem),
                    };
                    previews.known.insert(shot, preview);
                    if is_missing && !mem::replace(&mut previews.has_told, true) {
                        s.toast(words(&Problem::MissingCodec), tx);
                    }
                });
        }
        Picture::Pending
    }
}
