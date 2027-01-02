use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use blikk_core::client::Answer;
use blikk_core::import::Shot;
use blikk_core::item::{
    Album, AlbumId, Drive, Item, ItemId, Library, LibraryId, LocalTime, Presence,
};
use blikk_core::paths::Paths;
use blikk_core::protocol::{Event, Request, Response};
use blikk_core::timeline::Timeline;
use rune::{FileDialogOptions, Tx, Waker};

use crate::dialogs::Dialog;
use crate::folders::Folders;
use crate::grid::Tiled;
use crate::importing::Importing;
use crate::layout::{Layout, Spot};
use crate::link::Link;
use crate::pictures::Pictures;
use crate::preferences::Preferences;
use crate::problems::words;
use crate::scroll::Scroll;
use crate::selection::Selection;
use crate::shell::{self, MARGIN};
use crate::texts::say;
use crate::viewer::{Sound, Target, Viewer};
use crate::{import_page, photos, welcome};

const TOAST_SECONDS: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Photos,
    Library(LibraryId),
    Albums,
    Album(AlbumId),
    Connect,
    Import,
    Settings,
}

impl Route {
    pub(crate) const fn has_photos(self) -> bool {
        matches!(self, Self::Photos | Self::Library(_) | Self::Album(_))
    }
}

pub(crate) struct Toast {
    pub(crate) text: String,
    until: f64,
}

enum Holding {
    Folder(usize),
    Item(Option<ItemId>, LocalTime),
}

struct Held {
    holding: Holding,
    below: f64,
}

pub(crate) struct State {
    pub(crate) link: Link,
    pub(crate) pictures: Option<Pictures>,
    pub(crate) waker: Option<Waker>,
    pub(crate) scale: f32,
    paths: Paths,
    pub(crate) preferences: Preferences,
    pub(crate) is_loaded: bool,
    pub(crate) timeline: Timeline,
    pub(crate) libraries: Vec<Library>,
    pub(crate) albums: Vec<Album>,
    pub(crate) new_drives: Vec<Drive>,
    pub(crate) put_off: HashSet<String>,
    pub(crate) pictures_folder: Option<PathBuf>,
    pub(crate) route: Route,
    pub(crate) shown: Vec<Item>,
    hidden: Vec<(LibraryId, usize)>,
    pub(crate) layout: Rc<Layout>,
    pub(crate) scroll: Rc<Scroll>,
    pub(crate) covers: HashMap<AlbumId, Item>,
    pub(crate) folders: Folders,
    pub(crate) sound: Sound,
    heading: f32,
    pub(crate) window: (f32, f32),
    pub(crate) selection: Selection<ItemId>,
    pub(crate) importing: Importing,
    pub(crate) viewer: Option<Viewer>,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) toast: Option<Toast>,
}

impl State {
    pub(crate) fn new(
        link: Link,
        preferences: Preferences,
        paths: Paths,
        window: (f32, f32),
    ) -> Self {
        Self {
            link,
            pictures: None,
            waker: None,
            scale: 1.0,
            paths,
            preferences,
            is_loaded: false,
            timeline: Timeline::default(),
            libraries: Vec::new(),
            albums: Vec::new(),
            new_drives: Vec::new(),
            put_off: HashSet::new(),
            pictures_folder: welcome::pictures_folder(),
            route: Route::Photos,
            shown: Vec::new(),
            hidden: Vec::new(),
            layout: Rc::default(),
            scroll: Rc::default(),
            covers: HashMap::new(),
            folders: Folders::default(),
            sound: Sound::default(),
            heading: 0.0,
            window,
            selection: Selection::default(),
            importing: Importing::default(),
            viewer: None,
            dialog: None,
            toast: None,
        }
    }

    pub(crate) fn equip(&mut self, waker: Waker) {
        self.pictures = Some(Pictures::new(Waker::clone(&waker), self.paths.clone()));
        self.waker = Some(waker);
    }

    pub(crate) fn receive(&mut self, event: Event, tx: &mut Tx) {
        let has_new_items = matches!(event, Event::Snapshot(_) | Event::Items(_));
        let is_new_connection = matches!(event, Event::Snapshot(_));
        match event {
            Event::Snapshot(snapshot) => {
                self.timeline = Timeline::new(snapshot.items);
                self.libraries = snapshot.libraries;
                self.albums = snapshot.albums;
                self.set_new_drives(snapshot.new_drives);
                self.importing.opening = None;
                let import = snapshot.import.or_else(|| self.importing.lose());
                self.set_import(import, tx);
                self.set_sources(snapshot.sources, tx);
                self.set_shots(snapshot.shots, tx);
                self.forget_looking();
                self.is_loaded = true;
                tx.instant();
            }
            Event::Libraries(libraries) => {
                let online = |libraries: &[Library]| -> Vec<_> {
                    libraries
                        .iter()
                        .filter(|library| library.presence == Presence::Online)
                        .map(|library| library.id)
                        .collect()
                };
                let has_same_photos = online(&self.libraries) == online(&libraries);
                self.libraries = libraries;
                if has_same_photos && self.is_route_known() {
                    return;
                }
            }
            Event::NewDrives(drives) => {
                self.set_new_drives(drives);
                return;
            }
            Event::Sources(sources) => {
                return self.set_sources(sources, tx);
            }
            Event::Import(import) => return self.set_import(import, tx),
            Event::Shots(shots) => return self.set_shots(shots, tx),
            Event::ShotStates(states) => return self.set_shot_states(states, tx),
            Event::Albums(albums) => {
                self.albums = albums;
                if !matches!(self.route, Route::Album(_) | Route::Albums) {
                    return;
                }
            }
            Event::Items(change) => self.timeline.apply(change),
            Event::Moved(library) => {
                if self.browsed() == Some(library) {
                    self.folders_changed(tx);
                }
                return;
            }
        }
        if self.libraries.is_empty() || !self.is_route_known() {
            let was_album = matches!(self.route, Route::Album(_));
            self.route = if was_album && !self.libraries.is_empty() {
                Route::Albums
            } else {
                Route::Photos
            };
        }
        self.refresh(tx);
        if has_new_items {
            self.folders_changed(tx);
        }
        if is_new_connection {
            self.view_again(tx);
        }
    }

    fn is_route_known(&self) -> bool {
        match self.route {
            Route::Photos | Route::Albums | Route::Connect | Route::Import | Route::Settings => {
                true
            }
            Route::Library(library) => self.library(library).is_some(),
            Route::Album(album) => self.album(album).is_some(),
        }
    }

    pub(crate) fn library(&self, id: LibraryId) -> Option<&Library> {
        self.libraries.iter().find(|library| library.id == id)
    }

    pub(crate) fn album(&self, id: AlbumId) -> Option<&Album> {
        self.albums.iter().find(|album| album.id == id)
    }

    pub(crate) fn online(&self) -> HashSet<LibraryId> {
        self.libraries
            .iter()
            .filter(|library| library.presence == Presence::Online)
            .map(|library| library.id)
            .collect()
    }

    pub(crate) fn hidden_by_drives(&self) -> Vec<(&Library, usize)> {
        let hidden = self.hidden.iter();
        hidden
            .filter_map(|(library, hidden)| Some((self.library(*library)?, *hidden)))
            .collect()
    }

    fn count_hidden(&self, members: Option<&HashSet<ItemId>>) -> Vec<(LibraryId, usize)> {
        self.libraries
            .iter()
            .filter(|library| library.presence == Presence::Offline)
            .filter(|library| match self.route {
                Route::Library(shown) => shown == library.id,
                Route::Photos
                | Route::Album(_)
                | Route::Albums
                | Route::Connect
                | Route::Import
                | Route::Settings => true,
            })
            .map(|library| {
                let hidden = self.timeline.items().iter().filter(|item| {
                    item.library == library.id
                        && members.is_none_or(|members| members.contains(&item.id))
                });
                (library.id, hidden.count())
            })
            .filter(|(_, hidden)| *hidden > 0)
            .collect()
    }

    fn route_members(&self) -> Option<HashSet<ItemId>> {
        let Route::Album(album) = self.route else {
            return None;
        };
        let items = self.album(album).map(|album| album.items.as_slice());
        Some(items.unwrap_or_default().iter().copied().collect())
    }

    pub(crate) fn refresh(&mut self, tx: &mut Tx) {
        let held = self.held_item();
        let online = self.online();
        let members = self.route_members();
        let browsed = self.browsed_items();
        self.shown = if self.route.has_photos() {
            self.timeline
                .items()
                .iter()
                .filter(|item| online.contains(&item.library))
                .filter(|item| match self.route {
                    Route::Library(library) => item.library == library,
                    Route::Photos
                    | Route::Album(_)
                    | Route::Albums
                    | Route::Connect
                    | Route::Import
                    | Route::Settings => members
                        .as_ref()
                        .is_none_or(|members| members.contains(&item.id)),
                })
                .filter(|item| {
                    browsed
                        .as_ref()
                        .is_none_or(|browsed| browsed.contains(&item.id))
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        self.hidden = self.count_hidden(members.as_ref());
        self.covers = self.find_covers(&online);
        self.find_folder_covers();
        self.selection.keep_shown(&self.shown);
        self.close_lost_viewer(tx);
        self.arrange(held, tx);
    }

    fn find_covers(&self, online: &HashSet<LibraryId>) -> HashMap<AlbumId, Item> {
        if self.route != Route::Albums {
            return HashMap::new();
        }
        let cover_of = |album: &Album| {
            let members: HashSet<_> = album.items.iter().copied().collect();
            let mut items = self.timeline.items().iter();
            items.find(|item| online.contains(&item.library) && members.contains(&item.id))
        };
        self.albums
            .iter()
            .filter_map(|album| Some((album.id, cover_of(album)?.clone())))
            .collect()
    }

    fn arrange(&mut self, held: Option<Held>, tx: &mut Tx) {
        let width = shell::photos_width(self);
        let row_height = self.preferences.row_height();
        (self.layout, self.heading) = if self.route == Route::Import {
            let layout = Layout::new(&self.importing.shown, width, row_height);
            (Rc::new(layout), import_page::heading_height(self))
        } else {
            let folders = self.subfolders().len();
            let layout = Layout::with_folders(folders, &self.shown, width, row_height);
            (Rc::new(layout), photos::heading_height(self))
        };
        let content = f64::from(self.heading + MARGIN) + self.layout.height;
        self.scroll
            .arrange(&self.layout, content - f64::from(self.window.1));
        if let Some(held) = held {
            let spot = match held.holding {
                Holding::Folder(folder) => Spot::Folder(folder),
                Holding::Item(item, taken) => Spot::Item(self.nearest(item, taken)),
            };
            let row = self.layout.row_with(spot);
            if let Some(row) = row.and_then(|row| self.layout.rows.get(row)) {
                let top = f64::from(self.heading) + row.top + held.below;
                self.scroll.jump(top, tx);
            }
        }
        tx.instant();
    }

    fn nearest(&self, item: Option<ItemId>, taken: LocalTime) -> usize {
        let position = item.and_then(|item| self.position(item));
        position.unwrap_or_else(|| {
            let (after, count) = if self.route == Route::Import {
                after(&self.importing.shown, taken)
            } else {
                after(&self.shown, taken)
            };
            after.min(count.saturating_sub(1))
        })
    }

    pub(crate) fn follow_heading(&mut self, tx: &mut Tx) {
        if self.route == Route::Import
            && (self.heading - import_page::heading_height(self)).abs() > f32::EPSILON
        {
            self.arrange(self.held_item(), tx);
        }
    }

    pub(crate) fn follow_shots(&mut self, tx: &mut Tx) {
        if self.route == Route::Import {
            self.arrange(self.held_item(), tx);
        }
    }

    pub(crate) fn reveal(&self, target: Target, tx: &mut Tx) {
        let index = self.place_of(target);
        let Some(index) = index else {
            return;
        };
        self.bring_into_view(Spot::Item(index), tx);
        let key = match target {
            Target::Item(item) => Item::key(item),
            Target::Shot(shot) => Shot::key(shot),
        };
        tx.focus_when_shown(key, false);
    }

    pub(crate) fn bring_into_view(&self, spot: Spot, tx: &mut Tx) {
        let row = self.layout.row_with(spot);
        let Some(row) = row.and_then(|row| self.layout.rows.get(row)) else {
            return;
        };
        let top = f64::from(self.heading) + row.top;
        let [height, window] = [row.height, self.window.1].map(f64::from);
        let seen = self.scroll.offset();
        if top < seen || top + height > seen + window {
            self.scroll
                .jump((top - (window - height) / 2.0).max(0.0), tx);
        }
    }

    fn held_item(&self) -> Option<Held> {
        let into = self.scroll.offset() - f64::from(self.heading);
        if into <= 0.0 {
            return None;
        }
        let spot = self.layout.first_spot_at(into)?;
        let holding = match spot {
            Spot::Folder(folder) => Holding::Folder(folder),
            Spot::Item(index) if self.route == Route::Import => {
                Holding::Item(None, self.importing.shown.get(index)?.taken)
            }
            Spot::Item(index) => {
                let item = self.shown.get(index)?;
                Holding::Item(Some(item.id), item.taken)
            }
        };
        let row = self.layout.rows.get(self.layout.row_with(spot)?)?;
        Some(Held {
            holding,
            below: into - row.top,
        })
    }

    pub(crate) fn first_in_view(&self) -> Option<Spot> {
        let into = self.scroll.offset() - f64::from(self.heading);
        self.layout.first_spot_at(into.max(0.0))
    }

    pub(crate) fn position(&self, item: ItemId) -> Option<usize> {
        self.shown.iter().position(|shown| shown.id == item)
    }

    pub(crate) fn place_of(&self, target: Target) -> Option<usize> {
        match target {
            Target::Item(item) => self.position(item),
            Target::Shot(shot) => self.importing.position(shot),
        }
    }

    pub(crate) fn resize(&mut self, width: f32, height: f32, tx: &mut Tx) {
        let scale = tx.scale();
        if (self.window, self.scale) != ((width, height), scale) {
            self.window = (width, height);
            self.scale = scale;
            self.arrange(self.held_item(), tx);
            self.keep_in_view();
        }
    }

    pub(crate) fn toggle_sidebar(&mut self, tx: &mut Tx) {
        self.preferences.toggle_sidebar();
        self.arrange(self.held_item(), tx);
    }

    pub(crate) fn set_row_height_step(&mut self, step: usize, tx: &mut Tx) {
        if self.preferences.set_row_height_step(step) {
            self.arrange(self.held_item(), tx);
        }
    }

    pub(crate) fn go_to(&mut self, route: Route, tx: &mut Tx) {
        if self.route == route {
            if self.is_below_top_folder() {
                self.open_root(tx);
            } else {
                tx.scroll_to(crate::scroll::TIMELINE, 0.0, 0.0);
            }
            return;
        }
        if self.route == Route::Import {
            self.importing.selection.clear();
            self.ask(Request::LeaveImport, |_, _, _| {});
        }
        self.enter(route, tx);
        self.open_root(tx);
    }

    pub(crate) fn enter(&mut self, route: Route, tx: &mut Tx) {
        self.route = route;
        self.folders = Folders::default();
        self.start_at_the_top();
        self.refresh(tx);
    }

    pub(crate) fn start_at_the_top(&mut self) {
        self.selection.clear();
        self.layout = Rc::default();
        self.scroll = Rc::default();
    }

    pub(crate) fn press_item(&mut self, item: ItemId, tx: &mut Tx) {
        if tx.mods().shift {
            self.selection.extend_to(&self.shown, item);
        } else if tx.mods().ctrl || !self.selection.is_empty() {
            self.selection.toggle(item);
        } else {
            self.open_viewer(Target::Item(item), tx);
        }
    }

    pub(crate) fn ask(
        &self,
        request: Request,
        on_done: impl FnOnce(&mut Self, Response, &mut Tx) + Send + 'static,
    ) {
        self.link
            .send(request, |state, answer: Answer, tx| match answer {
                Ok(response) => on_done(state, response, tx),
                Err(problem) => state.toast(words(&problem), tx),
            });
    }

    pub(crate) fn toast(&mut self, text: impl Into<String>, tx: &mut Tx) {
        let until = tx.clock() + TOAST_SECONDS;
        self.toast = Some(Toast {
            text: text.into(),
            until,
        });
        tx.wake_after(Duration::from_secs_f64(TOAST_SECONDS));
    }

    pub(crate) fn choose_library(tx: &mut Tx, directory: Option<PathBuf>) {
        let options = FileDialogOptions {
            title: say!("libraries.choose").to_owned(),
            directory,
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, |state: &mut Self, answer, tx| match answer {
            Ok(Some(folder)) => state.add_library(&folder),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!("no folder window: {error}");
                state.toast(say!("problem.folder_window"), tx);
            }
        });
    }

    pub(crate) fn add_library(&self, folder: &Path) {
        let name = folder.file_name().map_or_else(
            || say!("photos.title").to_owned(),
            |name| name.to_string_lossy().into(),
        );
        let request = Request::AddLibrary {
            name,
            folder: folder.to_owned(),
        };
        self.ask(request, |state, _, tx| {
            if state.route == Route::Settings {
                state.toast(say!("libraries.added"), tx);
            }
        });
    }

    pub(crate) fn show_logs(&mut self, tx: &mut Tx) {
        self.show_in_files(&self.paths.service_log(), tx);
    }

    pub(crate) fn show_in_files(&mut self, path: &Path, tx: &mut Tx) {
        if let Err(error) = tx.reveal_path(path) {
            tracing::warn!("could not show {}: {error}", path.display());
            self.toast(say!("problem.reveal"), tx);
        }
    }

    pub(crate) fn poll(&mut self, clock: f64, tx: &mut Tx) -> bool {
        self.look_again(tx);
        let is_over = self
            .toast
            .as_ref()
            .is_some_and(|toast| toast.until <= clock);
        if is_over {
            self.toast = None;
        }
        let has_photo = self.pictures.as_ref().is_some_and(Pictures::has_arrivals);
        let viewer_changed = self
            .viewer
            .as_mut()
            .is_some_and(|viewer| viewer.poll(clock, tx));
        is_over || has_photo || viewer_changed
    }
}

fn after(shown: &[impl Tiled], taken: LocalTime) -> (usize, usize) {
    let after = shown.partition_point(|item| item.taken() > taken);
    (after, shown.len())
}
