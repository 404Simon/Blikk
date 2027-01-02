use std::rc::Rc;

use rune::{Cursor, Drag, El, Phase, PointerEvent, Tx, el, row, text};

use crate::days::month_label;
use crate::state::State;
use crate::texts::say;
use crate::theme::{self, Palette};

pub(crate) const WIDTH: f32 = 56.0;
const INSET: f32 = 20.0;
const YEAR_SPACE: f32 = 18.0;
const DOT_SPACE: f32 = 7.0;
const DOT: f32 = 3.0;
const MARKER: f32 = 2.0;
const BUBBLE: f32 = 26.0;
const STEP: f64 = 400.0;

pub(crate) fn track(height: f32) -> f32 {
    (height - INSET * 2.0).max(1.0)
}

enum Mark {
    Year { at: f32, year: i16 },
    Month { at: f32 },
}

fn marks(s: &State, track: f32) -> Vec<Mark> {
    let mut marks = Vec::new();
    let mut year = None;
    let mut next_year = 0.0;
    let mut next_dot = 0.0;
    for month in &s.layout.months {
        let at = s.scroll.share_of(month.top) * track;
        let this_year = month.first_day.year();
        if year != Some(this_year) && at >= next_year {
            year = Some(this_year);
            marks.push(Mark::Year {
                at,
                year: this_year,
            });
            next_year = at + YEAR_SPACE;
            next_dot = at + YEAR_SPACE;
        } else if at >= next_dot {
            marks.push(Mark::Month { at });
            next_dot = at + DOT_SPACE;
        }
    }
    marks
}

pub(crate) fn view(s: &State, p: &Palette, height: f32) -> El {
    let track = track(height);
    let marks = marks(s, track).into_iter().map(|mark| match mark {
        Mark::Year { at, year } => text(year.to_string())
            .font(theme::tabular(theme::TINY_STRONG))
            .color(p.soft)
            .pin(None, Some(at + INSET - 7.0), Some(14.0), None),
        Mark::Month { at } => el().size(DOT, DOT).radius(DOT / 2.0).fill(p.lifted).pin(
            None,
            Some(at + INSET - DOT / 2.0),
            Some(20.0),
            None,
        ),
    });
    let pointed = Rc::clone(&s.scroll);
    let current = s
        .layout
        .month_at(s.scroll.offset())
        .map_or_else(String::new, |month| month_label(month.first_day));
    let bubble = row()
        .pin(None, Some(INSET - BUBBLE / 2.0), Some(WIDTH - 20.0), None)
        .h(BUBBLE)
        .w(120.0)
        .justify_center()
        .items_center()
        .radius(BUBBLE / 2.0)
        .fill(p.ink)
        .group_opacity(0.0, 1.0)
        .live_offset(&pointed.pointer)
        .inert()
        .a11y_hidden()
        .child(
            text(current.as_str())
                .font(theme::SMALL_STRONG)
                .color(p.page)
                .live_text_reflow(&pointed.label),
        );
    el().key("scrubber")
        .role("slider")
        .label(say!("photos.timeline"))
        .a11y_value(current)
        .range_value(s.scroll.offset(), 0.0, s.layout.height.max(1.0))
        .range_step(STEP)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .pin(None, Some(0.0), Some(0.0), None)
        .size(WIDTH, height)
        .hover_group()
        .on_step(move |s: &mut State, steps, tx| {
            let to = f64::from(steps).mul_add(STEP, s.scroll.offset());
            let to = s.scroll.point_at(s.scroll.share_of(to), track);
            s.scroll.jump(to, tx);
        })
        .on_set_value(move |s: &mut State, offset, tx| {
            let to = s.scroll.point_at(s.scroll.share_of(offset), track);
            s.scroll.jump(to, tx);
        })
        .on_pointer_move_any(move |at: PointerEvent, _: &mut Tx| {
            pointed.point_at((at.y - INSET) / track, track);
        })
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            if drag.phase == Phase::Up {
                return;
            }
            let offset = s.scroll.point_at((drag.y - INSET) / track, track);
            s.scroll.jump(offset, tx);
        })
        .children(marks)
        .child(
            el().pin(None, Some(INSET - MARKER / 2.0), Some(0.0), None)
                .size(12.0, MARKER)
                .radius(MARKER / 2.0)
                .fill(p.accent)
                .live_offset(&s.scroll.marker),
        )
        .child(bubble)
}
