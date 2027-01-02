use rune::{El, ScrollSpec, Tx, col, row, text};

use crate::dialogs::entry;
use crate::icons::Icon;
use crate::importing::icon_of;
use crate::shell::{MARGIN, Scene};
use crate::state::State;
use crate::texts::say;
use crate::theme::{self, Palette};

const TITLE: f32 = 60.0;
const WIDTH: f32 = 560.0;

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        state: s,
        palette: p,
        width,
        height,
        ..
    } = scene;
    let sources = s.importing.sources.iter().enumerate();
    let sources = sources.map(|(index, source)| {
        let key = format!("connected-{index}");
        let action = say!("import.action").to_owned();
        let connected = source.clone();
        entry(p, key, icon_of(source), &source.name, Some(action))
            .on_press(move |s: &mut State, tx: &mut Tx| s.import_from(connected.clone(), tx))
    });
    col()
        .key("connect")
        .size(*width, *height)
        .px(MARGIN)
        .pb(MARGIN)
        .scroll(ScrollSpec::default())
        .child(
            row().h(TITLE).items_center().child(
                text(say!("connect.title"))
                    .role("heading")
                    .font(theme::TITLE)
                    .color(p.ink),
            ),
        )
        .child(
            col()
                .w_full()
                .max_w(WIDTH)
                .gap(24.0)
                .children(sources)
                .child(
                    text(say!("connect.about"))
                        .font(theme::BODY)
                        .color(p.soft)
                        .wrap(),
                )
                .child(guide(
                    p,
                    Icon::Phone,
                    say!("connect.android"),
                    &[
                        say!("connect.cable"),
                        say!("connect.android_notification"),
                        say!("connect.android_choose"),
                    ],
                ))
                .child(guide(
                    p,
                    Icon::Phone,
                    say!("connect.iphone"),
                    &[say!("connect.cable"), say!("connect.iphone_trust")],
                ))
                .child(guide(
                    p,
                    Icon::Import,
                    say!("connect.drive"),
                    &[say!("connect.drive_plug_in")],
                )),
        )
}

fn guide(p: &Palette, icon: Icon, device: &str, steps: &[&str]) -> El {
    let is_list = steps.len() > 1;
    let steps = (1..).zip(steps).map(|(number, step)| {
        row()
            .w_full()
            .gap(8.0)
            .children(is_list.then(|| {
                text(format!("{number}."))
                    .font(theme::tabular(theme::BODY))
                    .color(p.soft)
            }))
            .child(text(*step).font(theme::BODY).color(p.ink).wrap().shrink())
    });
    row()
        .w_full()
        .gap(14.0)
        .child(icon.draw(24.0).color(p.soft))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .child(
                    text(device)
                        .role("heading")
                        .font(theme::HEADING)
                        .color(p.ink),
                )
                .children(steps),
        )
}
