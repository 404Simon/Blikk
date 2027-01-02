use blikk_core::import::Source;
use blikk_core::item::{Library, Place, Presence, Progress};
use rune::{El, ScrollSpec, Spring, Tx, col, el, row, text};

use crate::icons::Icon;
use crate::importing::icon_of;
use crate::numbers::share;
use crate::shell::Scene;
use crate::state::{Route, State};
use crate::texts::{number, say};
use crate::theme::{self, CONTROL, ICON, Palette, RADIUS};
use crate::widgets::{icon_button, pressable, progress};

const OPEN: f32 = 200.0;
const RAIL: f32 = 48.0;
const PADDING: f32 = 8.0;

pub(crate) const fn width(s: &State) -> f32 {
    if s.preferences.has_sidebar {
        OPEN
    } else {
        RAIL
    }
}

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        state: s,
        palette: p,
        height,
        ..
    } = scene;
    let is_open = s.preferences.has_sidebar;
    let libraries = s
        .libraries
        .iter()
        .map(|library| library_entry(s, p, library, is_open));
    let divider = || (!is_open).then(|| el().w_full().h(1.0).my(10.0).fill(p.line));
    let sources = s.importing.sources.iter().enumerate();
    let sources = sources.map(|(index, source)| source_entry(s, p, source, index, is_open));
    let places = col()
        .key("places")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .gap(2.0)
        .scroll(ScrollSpec::default())
        .child(entry(
            s,
            p,
            Icon::Photos,
            say!("photos.title"),
            "photos",
            Route::Photos,
            None,
        ))
        .child(entry(
            s,
            p,
            Icon::Album,
            say!("albums.title"),
            "albums",
            Route::Albums,
            None,
        ))
        .children(is_open.then(|| section(p, say!("libraries.title"))))
        .children(divider())
        .children(libraries)
        .children(is_open.then(|| section(p, say!("sidebar.import_from"))))
        .children(divider())
        .children(sources)
        .child(entry(
            s,
            p,
            Icon::Plus,
            say!("connect.title"),
            "connect",
            Route::Connect,
            None,
        ));
    col()
        .key("sidebar")
        .role("navigation")
        .label(say!("sidebar.title"))
        .absolute(0.0, 0.0)
        .h(*height)
        .animated_width(width(s), Spring::new(0.28, 0.0))
        .clip_x()
        .padding(PADDING)
        .gap(12.0)
        .fill(p.side)
        .child(
            row()
                .w_full()
                .h(CONTROL)
                .items_center()
                .child(
                    icon_button(
                        p.ink,
                        "toggle-sidebar",
                        Icon::Sidebar,
                        say!("sidebar.toggle"),
                    )
                    .help_keys([say!("key.control"), "B"])
                    .expanded(is_open)
                    .on_press(|s: &mut State, tx: &mut Tx| s.toggle_sidebar(tx)),
                )
                .children(is_open.then(|| text("Blikk").font(theme::HEADING).color(p.ink).pl(6.0))),
        )
        .child(places)
        .child(entry(
            s,
            p,
            Icon::Settings,
            say!("settings.title"),
            "settings",
            Route::Settings,
            None,
        ))
}

fn section(p: &Palette, title: &str) -> El {
    text(title)
        .font(theme::SMALL_STRONG)
        .color(p.soft)
        .px(8.0)
        .pt(16.0)
        .pb(6.0)
}

fn entry(
    s: &State,
    p: &Palette,
    icon: Icon,
    label: &str,
    key: &str,
    route: Route,
    note: Option<El>,
) -> El {
    let is_current = match route {
        Route::Albums => matches!(s.route, Route::Albums | Route::Album(_)),
        Route::Photos
        | Route::Library(_)
        | Route::Album(_)
        | Route::Connect
        | Route::Import
        | Route::Settings => s.route == route,
    };
    let is_open = s.preferences.has_sidebar;
    link(p, icon, label, key, is_current, is_open, note)
        .on_press(move |s: &mut State, tx: &mut Tx| s.go_to(route, tx))
}

fn link(
    p: &Palette,
    icon: Icon,
    label: &str,
    key: &str,
    is_current: bool,
    is_open: bool,
    note: Option<El>,
) -> El {
    let (fill, ink) = if is_current {
        (p.accent.alpha(0.14), p.accent_text)
    } else {
        (p.side, p.ink)
    };
    let name = row()
        .w_full()
        .h(CONTROL)
        .px(7.5)
        .gap(10.0)
        .items_center()
        .child(icon.draw(ICON).color(ink))
        .children(is_open.then(|| {
            text(label)
                .font(theme::BODY_STRONG)
                .color(ink)
                .truncate()
                .grow(1.0)
        }));
    let element = pressable(col().key(format!("go-{key}")), "link", label)
        .a11y_selected(is_current)
        .w_full()
        .radius(RADIUS)
        .fill(fill)
        .hover_fill(if is_current { fill } else { p.hover })
        .child(name)
        .children(note);
    if is_open {
        element
    } else {
        element.help(label)
    }
}

fn library_entry(s: &State, p: &Palette, library: &Library, is_open: bool) -> El {
    let icon = match library.place {
        Place::Folder(_) => Icon::Folder,
        Place::Drive { .. } => Icon::Drive,
    };
    let key = format!("library-{}", library.id.0);
    let is_offline = library.presence == Presence::Offline;
    let note = is_open
        .then(|| {
            if is_offline {
                return Some(
                    text(say!("libraries.not_connected"))
                        .font(theme::SMALL)
                        .color(p.soft)
                        .key(format!("offline-{key}"))
                        .pl(34.0)
                        .pb(6.0),
                );
            }
            let Progress { done, total } = library.progress?;
            Some(progress_note(
                p,
                say!("import.action"),
                done,
                total,
                share(done, total),
            ))
        })
        .flatten();
    let described_by = format!("offline-{key}");
    let route = Route::Library(library.id);
    let element = entry(s, p, icon, &library.name, &key, route, note);
    if is_offline && is_open {
        element.described_by(described_by)
    } else {
        element
    }
}

fn progress_note(p: &Palette, what: &str, done: u64, total: u64, share: f32) -> El {
    col()
        .w_full()
        .pl(34.0)
        .pr(10.0)
        .pb(8.0)
        .gap(6.0)
        .child(progress(p, what, share))
        .child(
            text(say!("progress", done = number(done), total = number(total)))
                .font(theme::tabular(theme::SMALL))
                .color(p.soft),
        )
}

fn source_entry(s: &State, p: &Palette, source: &Source, index: usize, is_open: bool) -> El {
    let import = s.importing.import.as_ref();
    let copying = import
        .filter(|import| import.source.device == source.device)
        .and_then(|import| import.copying);
    let note = copying.filter(|_| is_open).map(|copying| {
        let share = share(copying.done_bytes, copying.total_bytes);
        progress_note(
            p,
            say!("import.copying"),
            copying.done,
            copying.total,
            share,
        )
    });
    let is_current = s.route == Route::Import
        && s.importing
            .source()
            .is_some_and(|open| open.device == source.device);
    let source = source.clone();
    let key = format!("source-{index}");
    link(
        p,
        icon_of(&source),
        &source.name,
        &key,
        is_current,
        is_open,
        note,
    )
    .on_press(move |s: &mut State, tx: &mut Tx| s.import_from(source.clone(), tx))
}
