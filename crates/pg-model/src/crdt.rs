use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{ActorId, Revision};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrSet<T: Ord + Clone> {
    values: BTreeMap<T, BTreeSet<ActorId>>,
    removed: BTreeMap<T, BTreeSet<ActorId>>,
}

impl<T: Ord + Clone> Default for OrSet<T> {
    fn default() -> Self {
        Self {
            values: BTreeMap::new(),
            removed: BTreeMap::new(),
        }
    }
}

impl<T: Ord + Clone> OrSet<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, value: T, tag: ActorId) {
        self.values.entry(value.clone()).or_default().insert(tag);
        self.removed.remove(&value);
    }

    pub fn remove(&mut self, value: &T, tags: &BTreeSet<ActorId>) {
        let adds = self.values.get(value).cloned().unwrap_or_default();
        let tombstones = self.removed.entry(value.clone()).or_default();
        for tag in adds {
            tombstones.insert(tag);
        }
        for tag in tags {
            tombstones.insert(*tag);
        }
        self.values.remove(value);
    }

    pub fn contains(&self, value: &T) -> bool {
        match (self.values.get(value), self.removed.get(value)) {
            (Some(adds), Some(removes)) => adds.iter().any(|tag| !removes.contains(tag)),
            (Some(_), None) => true,
            _ => false,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.values.keys().filter(|value| self.contains(value))
    }

    pub fn merge(&mut self, other: &Self) {
        for (value, tags) in &other.values {
            let entry = self.values.entry(value.clone()).or_default();
            entry.extend(tags.iter().cloned());
        }
        for (value, tags) in &other.removed {
            let entry = self.removed.entry(value.clone()).or_default();
            entry.extend(tags.iter().cloned());
        }
    }

    /// Deterministic order by the underlying `Ord` of values.
    pub fn ordered(&self) -> Vec<T> {
        let mut values: Vec<T> = self.iter().cloned().collect();
        values.sort();
        values
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lww<T: Clone> {
    pub value: T,
    pub revision: Option<Revision>,
}

impl<T: Clone> Lww<T> {
    pub fn set(&mut self, value: T, revision: Revision) {
        if self.revision.is_none_or(|current| current < revision) {
            self.value = value;
            self.revision = Some(revision);
        }
    }

    pub fn merge(&mut self, other: &Self) {
        match (self.revision, other.revision) {
            (Some(current), Some(incoming)) if incoming > current => {
                self.value = other.value.clone();
                self.revision = Some(incoming);
            }
            (None, Some(incoming)) => {
                self.value = other.value.clone();
                self.revision = Some(incoming);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(n: u128) -> ActorId {
        ActorId::from_u128(n)
    }

    #[test]
    fn or_set_concurrent_add_wins() {
        let mut left = OrSet::new();
        left.add("a", actor(1));
        left.remove(&"a", &std::collections::BTreeSet::new());

        let mut right = OrSet::new();
        right.add("a", actor(2));

        left.merge(&right);
        assert!(left.contains(&"a"));
    }

    #[test]
    fn lww_uses_revision_order() {
        let mut left = Lww {
            value: 1,
            revision: Some(Revision::new(1, actor(1))),
        };
        let right = Lww {
            value: 2,
            revision: Some(Revision::new(2, actor(2))),
        };
        left.merge(&right);
        assert_eq!(left.value, 2);

        let stale = Lww {
            value: 3,
            revision: Some(Revision::new(1, actor(2))),
        };
        left.merge(&stale);
        assert_eq!(left.value, 2);
    }
}
