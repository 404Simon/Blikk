use std::collections::HashSet;

use blikk_core::item::{Item, ItemId};

#[derive(Default)]
pub(crate) struct Selection {
    items: HashSet<ItemId>,
    anchor: Option<ItemId>,
}

impl Selection {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn contains(&self, item: ItemId) -> bool {
        self.items.contains(&item)
    }

    pub(crate) fn has_all(&self, items: &[Item]) -> bool {
        !items.is_empty() && items.iter().all(|item| self.contains(item.id))
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.anchor = None;
    }

    pub(crate) fn toggle(&mut self, item: ItemId) {
        if !self.items.remove(&item) {
            self.items.insert(item);
        }
        self.anchor = Some(item);
    }

    pub(crate) fn toggle_all(&mut self, items: &[Item]) {
        if self.has_all(items) {
            for item in items {
                self.items.remove(&item.id);
            }
        } else {
            self.items.extend(items.iter().map(|item| item.id));
        }
        self.anchor = None;
    }

    pub(crate) fn extend_to(&mut self, shown: &[Item], item: ItemId) {
        let position = |wanted| shown.iter().position(|item| item.id == wanted);
        let ends = self.anchor.and_then(position).zip(position(item));
        let Some((anchor, end)) = ends else {
            return self.toggle(item);
        };
        let range = anchor.min(end)..=anchor.max(end);
        let between = shown.get(range).unwrap_or_default();
        self.items.extend(between.iter().map(|item| item.id));
    }

    pub(crate) fn keep_shown(&mut self, shown: &[Item]) {
        if self.items.is_empty() {
            return;
        }
        let mut kept = HashSet::with_capacity(self.items.len());
        kept.extend(
            shown
                .iter()
                .map(|item| item.id)
                .filter(|item| self.items.contains(item)),
        );
        self.items = kept;
    }

    pub(crate) fn in_order(&self, shown: &[Item]) -> Vec<ItemId> {
        shown
            .iter()
            .map(|item| item.id)
            .filter(|item| self.contains(*item))
            .collect()
    }
}
