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

pub fn reconcile(known: Vec<Known>, found: Vec<Found>) -> Plan {
    let mut plan = Plan::default();
    let mut missing: HashMap<PathBuf, Known> = known
        .into_iter()
        .map(|known| (known.path.clone(), known))
        .collect();
    let mut unknown = Vec::new();
    for found in found {
        match missing.remove(&found.path) {
            Some(known) if known.stamp == found.stamp => {}
            Some(known) => plan.changed.push((known.id, found.stamp)),
            None => unknown.push(found),
        }
    }

    let mut candidates: HashMap<Stamp, Vec<Known>> = HashMap::new();
    for known in missing.into_values() {
        candidates.entry(known.stamp).or_default().push(known);
    }
    for found in unknown {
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
            None => plan.added.push(found),
        }
    }
    plan.removed = candidates
        .into_values()
        .flatten()
        .map(|known| known.id)
        .collect();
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
    fn an_edited_file_is_changed_and_a_missing_one_removed() {
        let plan = reconcile(
            vec![known(1, "a.jpg", 5), known(2, "b.jpg", 6)],
            vec![found("a.jpg", 9)],
        );

        assert_eq!(plan.changed, [(ItemId(1), stamp(9))]);
        assert_eq!(plan.removed, [ItemId(2)]);
    }
}
