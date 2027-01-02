use std::collections::HashMap;
use std::path::PathBuf;

use blikk_core::item::ItemId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub bytes: u64,
    pub modified: i64,
    pub inode: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub stamp: Stamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub id: ItemId,
    pub path: PathBuf,
    pub stamp: Stamp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub added: Vec<Found>,
    pub changed: Vec<(ItemId, Stamp)>,
    pub moved: Vec<(ItemId, PathBuf)>,
    pub removed: Vec<ItemId>,
}

impl Plan {
    pub const fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.changed.is_empty()
            && self.moved.is_empty()
            && self.removed.is_empty()
    }
}

pub fn reconcile(known: Vec<Known>, mut found: Vec<Found>) -> Plan {
    let mut plan = Plan::default();
    let mut known: HashMap<PathBuf, Known> = known
        .into_iter()
        .map(|known| (known.path.clone(), known))
        .collect();
    found.retain(|found| {
        let is_same = |known: &Known| known.stamp == found.stamp;
        let is_untouched = known.get(&found.path).is_some_and(is_same);
        if is_untouched {
            known.remove(&found.path);
        }
        !is_untouched
    });

    let mut candidates: HashMap<Stamp, Vec<Known>> = HashMap::new();
    for known in known.into_values() {
        candidates.entry(known.stamp).or_default().push(known);
    }
    let mut unknown = Vec::new();
    for found in found {
        let origin = candidates.get_mut(&found.stamp).and_then(|candidates| {
            let same_name = candidates
                .iter()
                .position(|known| known.path.file_name() == found.path.file_name());
            match (same_name, candidates.len()) {
                (Some(index), _) => Some(candidates.swap_remove(index)),
                (None, 1) => candidates.pop(),
                (None, _) => None,
            }
        });
        match origin {
            Some(known) => plan.moved.push((known.id, found.path)),
            None => unknown.push(found),
        }
    }

    let mut left: HashMap<PathBuf, ItemId> = candidates
        .into_values()
        .flatten()
        .map(|known| (known.path, known.id))
        .collect();
    for found in unknown {
        match left.remove(&found.path) {
            Some(id) => plan.changed.push((id, found.stamp)),
            None => plan.added.push(found),
        }
    }
    plan.removed = left.into_values().collect();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn stamp(bytes: u64) -> Stamp {
        Stamp {
            bytes,
            modified: 7,
            inode: None,
        }
    }

    fn known(id: i64, path: &str, bytes: u64) -> Known {
        Known {
            id: ItemId(id),
            path: path.into(),
            stamp: stamp(bytes),
        }
    }

    fn found(path: &str, bytes: u64) -> Found {
        Found {
            path: path.into(),
            stamp: stamp(bytes),
        }
    }

    #[test]
    fn a_renamed_file_keeps_its_identity() {
        let plan = reconcile(vec![known(1, "a.jpg", 5)], vec![found("trip/b.jpg", 5)]);

        let moved = vec![(ItemId(1), "trip/b.jpg".into())];
        assert_eq!(
            plan,
            Plan {
                moved,
                ..Plan::default()
            }
        );
    }

    #[test]
    fn identical_files_are_told_apart_by_their_names() {
        let plan = reconcile(
            vec![known(1, "a.jpg", 5), known(2, "b.jpg", 5)],
            vec![found("trip/b.jpg", 5), found("trip/a.jpg", 5)],
        );

        assert_eq!(
            plan.moved,
            [
                (ItemId(2), "trip/b.jpg".into()),
                (ItemId(1), "trip/a.jpg".into())
            ]
        );
    }

    #[test]
    fn a_file_that_replaces_another_keeps_its_own_identity() {
        let plan = reconcile(
            vec![known(1, "a.jpg", 5), known(2, "b.jpg", 6)],
            vec![found("a.jpg", 6)],
        );

        let moved = vec![(ItemId(2), "a.jpg".into())];
        let removed = vec![ItemId(1)];
        assert_eq!(
            plan,
            Plan {
                moved,
                removed,
                ..Plan::default()
            }
        );
    }

    #[test]
    fn an_edited_file_is_changed_and_a_missing_one_removed() {
        let plan = reconcile(
            vec![known(1, "a.jpg", 5), known(2, "b.jpg", 6)],
            vec![found("a.jpg", 9)],
        );

        assert_eq!(plan.changed, [(ItemId(1), stamp(9))]);
        assert_eq!(plan.removed, [ItemId(2)]);
    }
}
