use std::iter;

use blikk_core::item::{Library, Place, Presence};
use blikk_core::protocol::VERSION;
use rune::{El, ScrollSpec, Tx, col, row, text};

use crate::dialogs::{self, Dialog};
use crate::icons::Icon;
use crate::preferences::Theme;
use crate::shell::{MARGIN, Scene};
use crate::state::State;
use crate::texts::{I18N, say};
use crate::theme::{self, ICON, Palette, RADIUS};
use crate::widgets::{Look, button, choice, icon_button};

const TITLE: f32 = 60.0;
const WIDTH: f32 = 560.0;

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        state: s,
        palette: p,
        width,
        height,
    } = scene;
    let themes = Theme::ALL.map(|theme| (theme.label(), theme == s.preferences.theme));
    let themes = choice(
        p,
        "theme",
        say!("settings.theme"),
        &themes,
        |s, index, _| {
            if let Some(theme) = Theme::ALL.get(index) {
                s.preferences.set_theme(*theme);
            }
        },
    );
    let appearance = col()
        .w_full()
        .gap(10.0)
        .child(setting(p, say!("settings.theme"), themes))
        .child(setting(p, say!("settings.language"), languages(s, p)));
    let libraries = col()
        .w_full()
        .gap(4.0)
        .children(s.libraries.iter().map(|library| library_row(p, library)))
        .child(
            button(p, "add-library", say!("libraries.add"), Look::Quiet)
                .self_start()
                .mt(12.0)
                .on_press(|_: &mut State, tx: &mut Tx| State::choose_library(tx, None)),
        );
    let note = say!("libraries.note");
    col()
        .key("settings")
        .size(*width, *height)
        .px(MARGIN)
        .pb(MARGIN)
        .scroll(ScrollSpec::default())
        .child(
            row().h(TITLE).items_center().child(
                text(say!("settings.title"))
                    .role("heading")
                    .font(theme::TITLE)
                    .color(p.ink),
            ),
        )
        .child(
            col()
                .w_full()
                .max_w(WIDTH)
                .gap(28.0)
                .child(section(p, say!("libraries.title"), Some(note), libraries))
                .child(section(p, say!("settings.appearance"), None, appearance))
                .child(about(p)),
        )
}

fn setting(p: &Palette, label: &str, control: El) -> El {
    row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .items_center()
        .justify_between()
        .child(text(label).font(theme::BODY).color(p.ink))
        .child(control)
}

fn languages(s: &State, p: &Palette) -> El {
    let chosen = s.preferences.language();
    let known = I18N.locales().iter();
    let options: Vec<_> = iter::once((say!("settings.system"), None))
        .chain(known.map(|locale| (locale.label(), Some(locale.id()))))
        .collect();
    let labels: Vec<_> = options
        .iter()
        .map(|(label, id)| (*label, *id == chosen))
        .collect();
    choice(
        p,
        "language",
        say!("settings.language"),
        &labels,
        move |s, index, _| {
            if let Some((_, language)) = options.get(index) {
                s.preferences.set_language(*language);
                s.toast = None;
            }
        },
    )
}

fn about(p: &Palette) -> El {
    let version = text(format!("Blikk {VERSION}"))
        .font(theme::SMALL)
        .color(p.soft);
    let logs =
        button(p, "show-logs", say!("settings.logs"), Look::Quiet).on_press(State::show_logs);
    row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .items_center()
        .justify_between()
        .child(version)
        .child(logs)
}

fn section(p: &Palette, title: &str, note: Option<&str>, content: El) -> El {
    col()
        .w_full()
        .gap(10.0)
        .child(
            col()
                .gap(2.0)
                .child(
                    text(title)
                        .role("heading")
                        .font(theme::HEADING)
                        .color(p.ink),
                )
                .children(note.map(|note| text(note).font(theme::BODY).color(p.soft).wrap())),
        )
        .child(content)
}

fn library_row(p: &Palette, library: &Library) -> El {
    let id = library.id;
    let (icon, place) = match &library.place {
        Place::Folder(folder) => (Icon::Folder, folder.display().to_string()),
        Place::Drive { folder, .. } => (
            Icon::Drive,
            say!("libraries.on_drive", folder = folder.display()),
        ),
    };
    let place = match library.presence {
        Presence::Online => place,
        Presence::Offline => say!("libraries.place_offline", place = place),
    };
    let name = library.name.as_str();
    row()
        .w_full()
        .min_h(52.0)
        .pl(14.0)
        .pr(8.0)
        .gap(14.0)
        .items_center()
        .radius(RADIUS)
        .fill(p.raised)
        .child(icon.draw(ICON).color(p.soft))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(name).font(theme::BODY_STRONG).color(p.ink).truncate())
                .child(
                    text(place)
                        .font(theme::SMALL)
                        .color(p.soft)
                        .truncate_middle(),
                ),
        )
        .child(
            icon_button(
                p.soft,
                &format!("rename-library-{}", id.0),
                Icon::Edit,
                &say!("libraries.rename", library = name),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| dialogs::rename_library(s, id, tx)),
        )
        .child(
            icon_button(
                p.soft,
                &format!("forget-library-{}", id.0),
                Icon::Trash,
                &say!("libraries.remove", library = name),
            )
            .on_press(move |s: &mut State| s.dialog = Some(Dialog::ForgetLibrary(id))),
        )
}
