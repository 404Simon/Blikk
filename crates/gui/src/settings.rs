use blikk_core::item::{Library, Place, Presence};
use blikk_core::protocol::VERSION;
use rune::{El, ScrollSpec, Tx, col, row, text};

use crate::dialogs::{self, Dialog};
use crate::icons::Icon;
use crate::preferences::Theme;
use crate::shell::{MARGIN, Scene};
use crate::state::State;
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
    let appearance = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(text("Theme").font(theme::BODY).color(p.ink))
        .child(choice(p, "theme", "Theme", &themes, |s, index| {
            if let Some(theme) = Theme::ALL.get(index) {
                s.preferences.set_theme(*theme);
            }
        }));
    let libraries = col()
        .w_full()
        .gap(4.0)
        .children(s.libraries.iter().map(|library| library_row(p, library)))
        .child(
            button(p, "add-library", "Add folder", Look::Quiet)
                .self_start()
                .mt(12.0)
                .on_press(|_: &mut State, tx: &mut Tx| State::choose_library(tx, None)),
        );
    let note = "Blikk never changes, moves or deletes a file in your libraries.";
    col()
        .key("settings")
        .size(*width, *height)
        .px(MARGIN)
        .pb(MARGIN)
        .scroll(ScrollSpec::default())
        .child(
            row().h(TITLE).items_center().child(
                text("Settings")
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
                .child(section(p, "Libraries", Some(note), libraries))
                .child(section(p, "Appearance", None, appearance))
                .child(
                    text(format!("Blikk {VERSION}"))
                        .font(theme::SMALL)
                        .color(p.soft),
                ),
        )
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
        Place::Drive { folder, .. } => (Icon::Drive, format!("Drive, {}", folder.display())),
    };
    let place = match library.presence {
        Presence::Online => place,
        Presence::Offline => format!("{place}, not connected"),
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
                &format!("Rename {name}"),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| dialogs::rename_library(s, id, tx)),
        )
        .child(
            icon_button(
                p.soft,
                &format!("forget-library-{}", id.0),
                Icon::Trash,
                &format!("Remove {name}"),
            )
            .on_press(move |s: &mut State| s.dialog = Some(Dialog::ForgetLibrary(id))),
        )
}
