use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rune::{Live, LiveText, ScrollPos, Tx};

use crate::days::month_label;
use crate::layout::Layout;
use crate::numbers::narrow;

pub(crate) const TIMELINE: &str = "timeline";

pub(crate) struct Scroll {
    offset: Cell<f64>,
    end: Cell<f64>,
    layout: RefCell<Rc<Layout>>,
    pub(crate) marker: Live<[f32; 2]>,
    pub(crate) pointer: Live<[f32; 2]>,
    pub(crate) label: LiveText,
}

impl Default for Scroll {
    fn default() -> Self {
        Self {
            offset: Cell::default(),
            end: Cell::default(),
            layout: RefCell::default(),
            marker: Live::new([0.0, 0.0]),
            pointer: Live::new([0.0, 0.0]),
            label: LiveText::new(""),
        }
    }
}

impl Scroll {
    pub(crate) const fn offset(&self) -> f64 {
        self.offset.get()
    }

    pub(crate) fn follow(self: &Rc<Self>, track: f32) -> impl Fn(ScrollPos) + use<> {
        let scroll = Rc::clone(self);
        move |position| {
            let [_, offset] = position.offset;
            scroll.offset.set(f64::from(offset));
            let share = scroll.share_of(f64::from(offset));
            scroll.marker.set([0.0, share * track]);
        }
    }

    pub(crate) fn arrange(&self, layout: &Rc<Layout>, end: f64) {
        self.end.set(end.max(0.0));
        self.layout.replace(Rc::clone(layout));
        self.name_month_at(self.offset());
    }

    fn name_month_at(&self, offset: f64) {
        if let Some(month) = self.layout.borrow().month_at(offset) {
            self.label.set(month_label(month.first_day));
        }
    }

    pub(crate) fn point_at(&self, share: f32, track: f32) -> f64 {
        let share = share.clamp(0.0, 1.0);
        let offset = f64::from(share) * self.end.get();
        self.pointer.set([0.0, share * track]);
        self.name_month_at(offset);
        offset
    }

    pub(crate) fn share_of(&self, top: f64) -> f32 {
        let end = self.end.get();
        if end > 0.0 {
            narrow((top / end).clamp(0.0, 1.0))
        } else {
            0.0
        }
    }

    pub(crate) fn jump(&self, offset: f64, tx: &mut Tx) {
        self.offset.set(offset);
        tx.scroll_to_instant_f64(TIMELINE, 0.0, offset);
    }
}
