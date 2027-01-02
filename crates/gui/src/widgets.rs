use std::rc::Rc;

use rune::{
    Align, Color, Cursor, El, LoopSpec, TextEdit, Transition, Tx, col, el, row, text, text_input,
};

use crate::icons::Icon;
use crate::state::State;
use crate::texts::say;
use crate::theme::{self, CONTROL, DIALOG_RADIUS, ICON, Palette, RADIUS};

const BUSY_SHARE: f32 = 0.3;
const BUSY_SECONDS: f64 = 1.2;
const DIALOG_WIDTH: f32 = 360.0;
pub(crate) const TICK: f32 = 18.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    Primary,
    Quiet,
    Danger,
}

pub(crate) fn pressable(element: El, role: &'static str, label: impl Into<String>) -> El {
    element
        .role(role)
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
}

pub(crate) fn button(p: &Palette, key: &str, label: &str, look: Look) -> El {
    let (fill, hover, ink) = match look {
        Look::Primary => (p.accent, p.accent.mix(Color::WHITE, 0.1), p.on_accent),
        Look::Quiet => (p.hover, p.lifted, p.ink),
        Look::Danger => (p.hover, p.lifted, p.danger),
    };
    pressable(el().key(key), "button", label)
        .h(CONTROL)
        .px(14.0)
        .center()
        .radius(CONTROL / 2.0)
        .fill(fill)
        .hover_fill(hover)
        .press_scale(0.97)
        .child(text(label).font(theme::BODY_STRONG).color(ink))
}

pub(crate) fn icon_button(ink: Color, key: &str, icon: Icon, label: &str) -> El {
    pressable(el().key(key), "button", label)
        .help(label)
        .size(CONTROL, CONTROL)
        .center()
        .radius(CONTROL / 2.0)
        .fill(ink.alpha(0.0))
        .hover_fill(ink.alpha(0.12))
        .press_scale(0.94)
        .child(icon.draw(ICON).color(ink))
}

pub(crate) fn enabled(element: El, on: bool) -> El {
    if on {
        element
    } else {
        element.disabled(true).opacity(0.5)
    }
}

pub(crate) fn tick(p: &Palette, radius: f32, mark: Option<Icon>) -> El {
    let (line, fill) = if mark.is_some() {
        (p.accent, p.accent)
    } else {
        (p.soft, p.popup)
    };
    el().size(TICK, TICK)
        .center()
        .radius(radius)
        .border(1.5, line)
        .fill(fill)
        .children(mark.map(|icon| icon.draw(12.0).color(p.on_accent)))
}

pub(crate) fn choice(
    p: &Palette,
    key: &str,
    label: &str,
    options: &[(&str, bool)],
    choose: impl Fn(&mut State, usize, &mut Tx) + 'static,
) -> El {
    let choose = Rc::new(choose);
    let options = options.iter().enumerate().map(|(index, (option, chosen))| {
        let (fill, hover, ink) = if *chosen {
            (p.popup, p.popup, p.ink)
        } else {
            (p.hover, p.lifted, p.soft)
        };
        let choose = Rc::clone(&choose);
        pressable(el().key(format!("{key}-{index}")), "radio", *option)
            .checked(*chosen)
            .h(26.0)
            .px(12.0)
            .center()
            .radius(RADIUS - 3.0)
            .fill(fill)
            .hover_fill(hover)
            .child(text(*option).font(theme::SMALL_STRONG).color(ink))
            .on_press(move |s: &mut State, tx: &mut Tx| choose(s, index, tx))
    });
    row()
        .role("radiogroup")
        .label(label)
        .padding(3.0)
        .gap(2.0)
        .radius(RADIUS)
        .fill(p.hover)
        .children(options)
}

pub(crate) fn progress(p: &Palette, label: &str, share: f32) -> El {
    el().role("progressbar")
        .label(label)
        .range_value(share.into(), 0.0, 1.0)
        .w_full()
        .h(4.0)
        .radius(2.0)
        .clip_rounded(2.0)
        .fill(p.lifted)
        .child(el().h(4.0).w_frac(share).radius(2.0).fill(p.accent))
}

pub(crate) fn busy_bar(p: &Palette, label: &str) -> El {
    el().role("progressbar")
        .label(label)
        .w_full()
        .h(4.0)
        .radius(2.0)
        .clip_rounded(2.0)
        .fill(p.lifted)
        .child(
            el().h(4.0)
                .w_frac(BUSY_SHARE)
                .radius(2.0)
                .fill(p.accent)
                .looping(
                    LoopSpec::slide(BUSY_SECONDS, [-1.0, 0.0], [1.0 / BUSY_SHARE, 0.0])
                        .essential(true),
                ),
        )
}

pub(crate) fn spinner(size: f32, color: Color) -> El {
    Icon::Busy
        .draw(size)
        .color(color)
        .looping(LoopSpec::rotation(BUSY_SECONDS).essential(true))
}

pub(crate) fn field(p: &Palette, edit: &TextEdit, key: &str, label: &str) -> El {
    text_input(edit, theme::BODY)
        .key(key)
        .label(label)
        .color(p.ink)
        .caret(p.ink, p.accent.alpha(0.35))
        .single_line()
        .select_all_on_focus(true)
        .h(36.0)
        .w_full()
        .px(12.0)
        .align_y(Align::Center)
        .radius(RADIUS)
        .fill(p.hover)
        .focus_border(p.accent)
}

pub(crate) fn dialog(p: &Palette, title: &str, height: f32, content: El) -> El {
    el().key("dialog")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .fill(p.scrim)
        .transition(Transition::opacity())
        .child(
            col()
                .role("dialog")
                .label(title)
                .w(DIALOG_WIDTH)
                .max_w_frac(0.94)
                .max_h(height * 0.85)
                .padding(20.0)
                .gap(14.0)
                .radius(DIALOG_RADIUS)
                .fill(p.popup)
                .border(1.0, p.line)
                .shadow(24.0, 64.0, Color::BLACK.alpha(0.3))
                .modal(true, |s: &mut State| s.dialog = None)
                .child(
                    text(title)
                        .role("heading")
                        .font(theme::HEADING)
                        .color(p.ink)
                        .wrap(),
                )
                .child(content),
        )
}

pub(crate) fn answers(
    p: &Palette,
    confirm: &str,
    look: Look,
    is_ready: bool,
    act: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            button(p, "cancel", say!("dialog.cancel"), Look::Quiet)
                .on_press(|s: &mut State| s.dialog = None),
        )
        .child(
            enabled(button(p, "confirm", confirm, look), is_ready)
                .default_button()
                .on_press(act),
        )
}
