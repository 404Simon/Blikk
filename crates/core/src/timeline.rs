use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::item::{Item, ItemId, LocalTime};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub upserted: Vec<Item>,
    pub removed: Vec<ItemId>,
}

impl Change {
    pub const fn is_empty(&self) -> bool {
        self.upserted.is_empty() && self.removed.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timeline {
    items: Vec<Item>,
}

const fn position(item: &Item) -> (Reverse<LocalTime>, Reverse<ItemId>) {
    (Reverse(item.taken), Reverse(item.id))
}

impl Timeline {
    pub fn new(mut items: Vec<Item>) -> Self {
        items.sort_unstable_by_key(position);
        Self { items }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn apply(&mut self, change: Change) {
        let removed: HashSet<_> = change.removed.into_iter().collect();
        let mut upserted: HashMap<_, _> = change
            .upserted
            .into_iter()
            .map(|item| (item.id, item))
            .collect();
        let mut is_sorted = true;
        self.items.retain_mut(|item| {
            if removed.contains(&item.id) {
                return false;
            }
            if let Some(newer) = upserted.remove(&item.id) {
                is_sorted &= newer.taken == item.taken;
                *item = newer;
            }
            true
        });
        if !upserted.is_empty() || !is_sorted {
            self.items.extend(upserted.into_values());
            self.items.sort_by_key(position);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{Kind, LibraryId, Thumbnail};

    fn item(id: i64, taken: i64) -> Item {
        Item {
            id: ItemId(id),
            library: LibraryId(1),
            taken: LocalTime(taken),
            size: None,
            kind: Kind::Photo,
            thumbnail: Thumbnail::Pending,
        }
    }

    fn ids(timeline: &Timeline) -> Vec<i64> {
        timeline.items().iter().map(|item| item.id.0).collect()
    }

    #[test]
    fn newest_items_come_first() {
        let timeline = Timeline::new(vec![item(1, 10), item(2, 30), item(3, 20)]);

        assert_eq!(ids(&timeline), [2, 3, 1]);
    }

    #[test]
    fn a_change_adds_moves_and_removes_items() {
        let mut timeline = Timeline::new(vec![item(1, 10), item(2, 30), item(3, 20)]);

        timeline.apply(Change {
            upserted: vec![item(1, 40), item(4, 25)],
            removed: vec![ItemId(3)],
        });

        assert_eq!(ids(&timeline), [1, 2, 4]);
    }

    #[test]
    fn an_item_added_and_removed_before_the_change_arrives_is_gone() {
        let mut timeline = Timeline::new(vec![item(1, 10)]);

        timeline.apply(Change {
            upserted: vec![],
            removed: vec![ItemId(1), ItemId(9)],
        });

        assert_eq!(timeline.items(), []);
    }
}
