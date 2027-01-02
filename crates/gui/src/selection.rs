use std::collections::HashSet;
use std::hash::Hash;

use crate::grid::Tiled;

pub(crate) struct Selection<Id> {
    items: HashSet<Id>,
    anchor: Option<Id>,
}

impl<Id> Default for Selection<Id> {
    fn default() -> Self {
        Self {
            items: HashSet::new(),
            anchor: None,
        }
    }
}

impl<Id: Copy + Eq + Hash + 'static> Selection<Id> {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn contains(&self, item: Id) -> bool {
        self.items.contains(&item)
    }

    pub(crate) fn has_all(&self, items: &[impl Tiled<Id = Id>]) -> bool {
        let mut items = selectable(items).peekable();
        items.peek().is_some() && items.all(|item| self.contains(item))
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.anchor = None;
    }

    pub(crate) fn toggle(&mut self, item: Id) {
        if !self.items.remove(&item) {
            self.items.insert(item);
        }
        self.anchor = Some(item);
    }

    pub(crate) fn toggle_all(&mut self, items: &[impl Tiled<Id = Id>]) {
        if self.has_all(items) {
            self.drop_all(selectable(items));
        } else {
            self.items.extend(selectable(items));
        }
        self.anchor = None;
    }

    pub(crate) fn drop_all(&mut self, items: impl Iterator<Item = Id>) {
        for item in items {
            self.items.remove(&item);
        }
    }

    pub(crate) fn extend_to(&mut self, shown: &[impl Tiled<Id = Id>], item: Id) {
        let position = |wanted| shown.iter().position(|item| item.id() == wanted);
        let ends = self.anchor.and_then(position).zip(position(item));
        let Some((anchor, end)) = ends else {
            return self.toggle(item);
        };
        let range = anchor.min(end)..=anchor.max(end);
        let between = shown.get(range).unwrap_or_default();
        self.items.extend(between.iter().map(Tiled::id));
    }

    pub(crate) fn keep_shown(&mut self, shown: &[impl Tiled<Id = Id>]) {
        if self.items.is_empty() {
            return;
        }
        let mut kept = HashSet::with_capacity(self.items.len());
        kept.extend(
            shown
                .iter()
                .map(Tiled::id)
                .filter(|item| self.items.contains(item)),
        );
        self.items = kept;
    }

    pub(crate) fn in_order(&self, shown: &[impl Tiled<Id = Id>]) -> Vec<Id> {
        shown
            .iter()
            .map(Tiled::id)
            .filter(|item| self.contains(*item))
            .collect()
    }
}

fn selectable<T: Tiled>(items: &[T]) -> impl Iterator<Item = T::Id> {
    let items = items.iter().filter(|item| item.can_be_selected());
    items.map(Tiled::id)
}
