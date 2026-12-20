//! Causal frontiers: the set of operation tips of the change DAG.
//!
//! A [`Frontier`] identifies a version by the ids of the latest operations
//! from each actor, rather than by a single total-order cursor. Multiple
//! concurrent tips can coexist, which is what makes branching/merging and
//! time travel possible. This is the compact counterpart to a
//! [`crate::VersionVector`] (full peer→counter map).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{ActorId, Revision};

/// Unique identifier of an operation in the causal DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OpId {
    pub lamport: u64,
    pub actor: ActorId,
}

impl OpId {
    pub fn new(lamport: u64, actor: ActorId) -> Self {
        Self { lamport, actor }
    }

    pub fn from_revision(revision: Revision) -> Self {
        Self::new(revision.lamport(), revision.peer())
    }

    pub fn to_revision(self) -> Revision {
        Revision::new(self.lamport, self.actor)
    }
}

/// The set of current causal tips (the maximal ops of the DAG). Concurrent
/// branches keep their own tip; an op stops being a tip once another op depends
/// on it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frontiers(BTreeSet<OpId>);

impl Frontiers {
    pub fn new() -> Self {
        Self(BTreeSet::new())
    }

    pub fn from_ids(ids: impl IntoIterator<Item = OpId>) -> Self {
        let mut f = Self::new();
        for id in ids {
            f.insert(id);
        }
        f
    }

    /// Add a tip without any causal information. Use [`Self::advance`] when the
    /// op's causal parents are known so replaced tips are dropped.
    pub fn insert(&mut self, id: OpId) {
        self.0.insert(id);
    }

    /// Record a newly observed op: it becomes a tip and each parent it names
    /// stops being a tip. Tips from concurrent branches are preserved.
    pub fn advance(&mut self, id: OpId, parents: impl IntoIterator<Item = OpId>) {
        for parent in parents {
            self.0.remove(&parent);
        }
        self.0.insert(id);
    }

    /// Union with another frontier.
    pub fn merge(&mut self, other: &Self) {
        self.0.extend(other.0.iter().copied());
    }

    /// True if `id` is exactly one of the current tips.
    pub fn contains(&self, id: OpId) -> bool {
        self.0.contains(&id)
    }

    /// True if `id` is exactly one of the current tips (no descendant yet).
    pub fn is_tip(&self, id: OpId) -> bool {
        self.0.contains(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = OpId> + '_ {
        self.0.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Stable digest used for change detection (e.g. layout / autosave stamps).
    pub fn digest(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.0.hash(&mut hasher);
        hasher.finish()
    }
}

impl<'a> IntoIterator for &'a Frontiers {
    type Item = OpId;
    type IntoIter = std::iter::Copied<std::collections::btree_set::Iter<'a, OpId>>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(lamport: u64, actor: u128) -> OpId {
        OpId::new(lamport, ActorId::from_u128(actor))
    }

    #[test]
    fn advance_drops_causal_parents_and_keeps_concurrent_tips() {
        let mut f = Frontiers::new();
        f.advance(op(1, 1), []);
        assert_eq!(f.len(), 1);
        // Concurrent branch: a second actor depends on the same root.
        f.advance(op(2, 2), [op(1, 1)]);
        assert_eq!(f.len(), 1);
        f.advance(op(2, 3), [op(1, 1)]);
        assert_eq!(f.len(), 2);
        assert!(f.is_tip(op(2, 2)) && f.is_tip(op(2, 3)));
        // A merge op depending on both branches replaces both tips.
        f.advance(op(3, 1), [op(2, 2), op(2, 3)]);
        assert_eq!(f.len(), 1);
        assert!(f.is_tip(op(3, 1)));
        assert!(!f.contains(op(2, 2)));
    }

    #[test]
    fn merge_unions_tips() {
        let mut a = Frontiers::from_ids([op(3, 1)]);
        let b = Frontiers::from_ids([op(5, 2), op(1, 3)]);
        a.merge(&b);
        assert_eq!(a.len(), 3);
        assert!(a.contains(op(5, 2)));
        assert!(a.contains(op(1, 3)));
    }

    #[test]
    fn serde_round_trip() {
        let f = Frontiers::from_ids([op(7, 1), op(2, 2)]);
        let json = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<Frontiers>(&json).unwrap(), f);
    }
}
