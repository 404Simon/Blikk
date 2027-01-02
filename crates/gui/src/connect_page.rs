use rune::{El, ScrollSpec, col, row, text};

use crate::icons::Icon;
use crate::shell::{MARGIN, Scene};
use crate::theme::{self, Palette};

const TITLE: f32 = 60.0;
const WIDTH: f32 = 560.0;

pub(crate) fn view(scene: &Scene) -> El {
    let Scene {
        palette: p,
        width,
        height,
        ..
    } = scene;
    col()
        .key("connect")
        .size(*width, *height)
        .px(MARGIN)
        .pb(MARGIN)
        .scroll(ScrollSpec::default())
        .child(
            row().h(TITLE).items_center().child(
                text("Connect a device")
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
                .child(
                    text("The import opens by itself as soon as Blikk sees the device. Nothing on it is ever changed.")
                        .font(theme::BODY)
                        .color(p.soft)
                        .wrap(),
                )
                .child(guide(
                    p,
                    Icon::Phone,
                    "Android phone",
                    &[
                        "Connect it with a cable and unlock it.",
                        "Swipe down and tap the notification about USB.",
                        "Choose “File transfer”. Most phones need this every time.",
                    ],
                ))
                .child(guide(
                    p,
                    Icon::Phone,
                    "iPhone",
                    &[
                        "Connect it with a cable and unlock it.",
                        "Tap “Trust” if it asks about this computer.",
                    ],
                ))
                .child(guide(
                    p,
                    Icon::Import,
                    "Memory card or drive",
                    &["Plug it in."],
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
