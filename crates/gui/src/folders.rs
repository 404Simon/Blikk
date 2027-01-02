use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use blikk_core::client::Answer;
use blikk_core::item::{Contents, Item, ItemId, LibraryId, Presence, Subfolder};
use blikk_core::protocol::{Request, Response};
use rune::{El, Tx, el, row, text};

use crate::cards::{self, Card, Cards};
use crate::icons::Icon;
use crate::layout::Spot;
use crate::numbers::float;
use crate::problems::words;
use crate::shell::photos_width;
use crate::state::{Route, State};
use crate::texts::{say, say_count};
use crate::theme::{self, Palette, RADIUS, SMALL_ICON};
use crate::viewer::Target;
use crate::widgets::{choice, pressable};

const SECONDS_BETWEEN_LOOKS: f64 = 1.0;
const SMALLEST_TARGET: f32 = 24.0;
const PARENT: f32 = 160.0;
const CURRENT: f32 = 140.0;
const STEP_GAP: f32 = 6.0;
pub(crate) const KEY: &str = "folder-";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    library: LibraryId,
    folder: PathBuf,
}

#[derive(Default)]
pub(crate) struct Folders {
    place: Option<Place>,
    contents: Contents,
    covers: HashMap<ItemId, Item>,
    wanted: Option<(u64, Place)>,
    asked: u64,
    is_stale: bool,
    next_look: f64,
    sought: Option<ItemId>,
}

impl State {
    pub(crate) fn browsed(&self) -> Option<LibraryId> {
        match self.route {
            Route::Library(library) => self.preferences.has_folders(library).then_some(library),
            Route::Photos
            | Route::Albums
            | Route::Album(_)
            | Route::Connect
            | Route::Import
            | Route::Settings => None,
        }
    }

    pub(crate) fn browsed_folder(&self) -> Option<&Path> {
        self.browsed()?;
        let place = self.folders.place.as_ref();
        Some(place.map_or_else(|| Path::new(""), |place| &place.folder))
    }

    pub(crate) fn browsed_items(&self) -> Option<HashSet<ItemId>> {
        self.browsed()?;
        Some(self.folders.contents.items.iter().copied().collect())
    }

    pub(crate) fn is_looking_into_folder(&self) -> bool {
        self.browsed().is_some() && self.folders.place.is_none()
    }

    pub(crate) fn is_below_top_folder(&self) -> bool {
        let wanted = self.folders.wanted.as_ref().map(|(_, place)| place);
        let place = wanted.or(self.folders.place.as_ref());
        self.browsed().is_some() && place.is_none_or(|place| !place.folder.is_empty())
    }

    pub(crate) fn subfolders(&self) -> &[Subfolder] {
        let library = self.browsed().and_then(|library| self.library(library));
        let is_online = library.is_some_and(|library| library.presence == Presence::Online);
        if is_online {
            &self.folders.contents.folders
        } else {
            &[]
        }
    }

    pub(crate) fn find_folder_covers(&mut self) {
        let covers: HashSet<_> = self
            .subfolders()
            .iter()
            .map(|folder| folder.cover)
            .collect();
        self.folders.covers = if covers.is_empty() {
            HashMap::new()
        } else {
            let items = self.timeline.items().iter();
            items
                .filter(|item| covers.contains(&item.id))
                .map(|item| (item.id, item.clone()))
                .collect()
        };
    }

    pub(crate) fn show_as_folders(&mut self, library: LibraryId, as_folders: bool, tx: &mut Tx) {
        if self.preferences.has_folders(library) != as_folders {
            self.preferences.set_folders(library, as_folders);
            self.enter(Route::Library(library), tx);
            self.open_root(tx);
        }
    }

    pub(crate) fn open_root(&mut self, tx: &Tx) {
        if let Some(library) = self.browsed() {
            self.open_folder(library, PathBuf::new(), tx);
        }
    }

    fn open_folder(&mut self, library: LibraryId, folder: PathBuf, tx: &Tx) {
        let place = Place { library, folder };
        let request = Request::Browse {
            library,
            folder: place.folder.clone(),
        };
        self.folders.asked += 1;
        let asked = self.folders.asked;
        self.folders.wanted = Some((asked, place));
        self.folders.is_stale = false;
        self.folders.next_look = tx.clock() + SECONDS_BETWEEN_LOOKS;
        self.link.send(request, move |s, answer, tx| {
            s.folder_answered(asked, answer, tx);
        });
    }

    fn folder_answered(&mut self, asked: u64, answer: Answer, tx: &mut Tx) {
        let wanted = self.folders.wanted.take_if(|(wanted, _)| *wanted == asked);
        let Some((_, place)) = wanted else {
            return;
        };
        if self.browsed() != Some(place.library) {
            return;
        }
        let contents = match answer {
            Ok(Response::Browsed(contents)) => contents,
            Ok(_) => return,
            Err(problem) => return self.toast(words(&problem), tx),
        };
        if contents.is_empty()
            && let Some(parent) = place.folder.parent()
        {
            return self.open_folder(place.library, parent.to_owned(), tx);
        }
        let is_new = self.folders.place.as_ref() != Some(&place);
        self.folders.contents = contents;
        let left = self.folders.place.replace(place);
        if is_new {
            tx.blur();
            self.start_at_the_top();
        }
        self.refresh(tx);
        if let Some(item) = self.folders.sought.take() {
            self.reveal(Target::Item(item), tx);
        } else if is_new && let Some(left) = left {
            self.focus_folder(&left.folder, tx);
        }
        self.look_again(tx);
    }

    fn focus_folder(&self, left: &Path, tx: &mut Tx) {
        let Some(name) = self
            .browsed_folder()
            .and_then(|folder| left.strip_prefix(folder).ok()?.iter().next())
        else {
            return;
        };
        let folders = self.subfolders();
        if let Some(index) = folders
            .iter()
            .position(|folder| folder.name == Path::new(name))
        {
            self.bring_into_view(Spot::Folder(index), tx);
            tx.focus_when_shown(format!("{KEY}{index}"), false);
        }
    }

    pub(crate) fn leave_folder(&mut self, tx: &Tx) -> bool {
        let Some(place) = &self.folders.place else {
            return false;
        };
        let (library, parent) = (place.library, place.folder.parent().map(Path::to_owned));
        let Some(parent) = parent.filter(|_| self.browsed() == Some(library)) else {
            return false;
        };
        self.open_folder(library, parent, tx);
        true
    }

    pub(crate) fn folders_changed(&mut self, tx: &mut Tx) {
        self.folders.is_stale = true;
        self.look_again(tx);
    }

    pub(crate) fn forget_looking(&mut self) {
        self.folders.wanted = None;
        self.folders.next_look = 0.0;
    }

    pub(crate) fn look_again(&mut self, tx: &mut Tx) {
        if !self.folders.is_stale || self.folders.wanted.is_some() {
            return;
        }
        let Some(library) = self.browsed() else {
            return;
        };
        let rest = self.folders.next_look - tx.clock();
        if rest > 0.0 {
            tx.wake_after(Duration::from_secs_f64(rest));
            return;
        }
        let place = self.folders.place.as_ref();
        let folder = place.map_or_else(PathBuf::new, |place| place.folder.clone());
        self.open_folder(library, folder, tx);
    }

    pub(crate) fn show_in_folder(&self, item: &Item) {
        let (id, library) = (item.id, item.library);
        self.ask(Request::FindFolder(id), move |s, response, tx| {
            let Response::FolderFound(folder) = response else {
                return;
            };
            let target = s.viewer.as_ref().map(|viewer| viewer.target);
            if target != Some(Target::Item(id)) || s.library(library).is_none() {
                return;
            }
            s.leave_viewer(tx);
            s.preferences.set_folders(library, true);
            s.enter(Route::Library(library), tx);
            s.folders.sought = Some(id);
            s.open_folder(library, folder, tx);
        });
    }
}

pub(crate) fn cards(s: &State, p: &Palette, folders: Range<usize>) -> El {
    let Cards { size, .. } = Cards::within(photos_width(s));
    let shown = s.subfolders().get(folders.clone()).unwrap_or_default();
    row()
        .w_full()
        .gap(cards::GAP)
        .children(folders.zip(shown).map(|(index, folder)| {
            let name = folder.name.clone();
            let card = Card {
                key: format!("{KEY}{index}"),
                name: &folder.name.to_string_lossy(),
                count: say_count!("items", folder.items),
                cover: s.folders.covers.get(&folder.cover),
                icon: Icon::Folder,
            };
            card.draw(s, p, size)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if let Some(place) = &s.folders.place {
                        let (library, folder) = (place.library, place.folder.join(&name));
                        s.open_folder(library, folder, tx);
                    }
                })
        }))
}

pub(crate) fn switch(s: &State, p: &Palette) -> Option<El> {
    let Route::Library(library) = s.route else {
        return None;
    };
    let as_folders = s.preferences.has_folders(library);
    let options = [
        (say!("photos.timeline"), !as_folders),
        (say!("photos.folders"), as_folders),
    ];
    let choose =
        move |s: &mut State, index, tx: &mut Tx| s.show_as_folders(library, index == 1, tx);
    Some(choice(
        p,
        "show-as",
        say!("photos.show_as"),
        &options,
        choose,
    ))
}

pub(crate) fn path(p: &Palette, place: (LibraryId, &str), folder: &Path, width: f32) -> El {
    let (library, library_name) = place;
    let name = |step: &Path| {
        step.file_name().map_or_else(
            || library_name.to_owned(),
            |name| name.to_string_lossy().into(),
        )
    };
    let parents: Vec<_> = folder.ancestors().skip(1).collect();
    let fitting = (1..=parents.len())
        .take_while(|count| float(count + 1) * PARENT + CURRENT <= width)
        .last()
        .unwrap_or(1);
    let steps = parents.iter().take(fitting).enumerate().rev();
    let steps = steps.map(|(distance, step)| {
        let hides_others = distance + 1 == fitting && fitting < parents.len();
        let shown = if hides_others {
            "…".to_owned()
        } else {
            name(step)
        };
        let target = step.to_path_buf();
        row()
            .gap(STEP_GAP)
            .items_center()
            .child(
                pressable(el().key(format!("parent-{distance}")), "link", name(step))
                    .radius(RADIUS)
                    .min_w(SMALLEST_TARGET)
                    .max_w(PARENT - SMALL_ICON - STEP_GAP * 2.0)
                    .child(text(shown).font(theme::TITLE).color(p.soft).truncate())
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.open_folder(library, target.clone(), tx);
                    }),
            )
            .child(Icon::ChevronRight.draw(SMALL_ICON).color(p.soft))
    });
    row()
        .shrink()
        .min_w(0.0)
        .gap(STEP_GAP)
        .items_center()
        .children(steps)
        .child(
            text(name(folder))
                .role("heading")
                .font(theme::TITLE)
                .color(p.ink)
                .truncate(),
        )
}
