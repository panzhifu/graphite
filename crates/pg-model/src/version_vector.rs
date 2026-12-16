//! Per-actor causal summary used for incremental synchronization.
//!
//! Maps each actor to the highest logical clock observed from it, so a peer
//! can express "seen A up to 5 and B up to 3" and compute exactly which ops a
//! remote peer is missing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{ActorId, Revision};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionVector(BTreeMap<ActorId, u64>);

impl VersionVector {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub fn get(&self, actor: ActorId) -> u64 {
        self.0.get(&actor).copied().unwrap_or(0)
    }

    /// Record a revision, keeping the maximum clock for its actor.
    pub fn observe(&mut self, revision: Revision) {
        let entry = self.0.entry(revision.peer()).or_insert(0);
        *entry = (*entry).max(revision.lamport());
    }

    /// Pointwise maximum of two vectors.
    pub fn merge(&mut self, other: &Self) {
        for (&actor, &clock) in &other.0 {
            let entry = self.0.entry(actor).or_insert(0);
            *entry = (*entry).max(clock);
        }
    }

    /// True if every component of `other` is covered by this vector.
    pub fn dominates(&self, other: &Self) -> bool {
        other
            .0
            .iter()
            .all(|(&actor, &clock)| self.get(actor) >= clock)
    }

    pub fn contains(&self, revision: Revision) -> bool {
        self.get(revision.peer()) >= revision.lamport()
    }

    pub fn pairs(&self) -> impl Iterator<Item = (ActorId, u64)> + '_ {
        self.0.iter().map(|(&actor, &clock)| (actor, clock))
    }

    pub fn from_pairs(pairs: impl IntoIterator<Item = (ActorId, u64)>) -> Self {
        let mut vv = Self::new();
        for (actor, clock) in pairs {
            let entry = vv.0.entry(actor).or_insert(0);
            *entry = (*entry).max(clock);
        }
        vv
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(id: u128) -> ActorId {
        ActorId::from_u128(id)
    }

    #[test]
    fn observe_keeps_maximum_per_actor() {
        let (a, b) = (actor(1), actor(2));
        let mut vv = VersionVector::new();
        vv.observe(Revision::new(3, a));
        vv.observe(Revision::new(1, a));
        vv.observe(Revision::new(2, b));
        assert_eq!(vv.get(a), 3);
        assert_eq!(vv.get(b), 2);
    }

    #[test]
    fn merge_and_dominance() {
        let (a, b) = (actor(1), actor(2));
        let mut full = VersionVector::new();
        full.observe(Revision::new(5, a));
        full.observe(Revision::new(3, b));
        let mut partial = VersionVector::new();
        partial.observe(Revision::new(4, a));
        assert!(full.dominates(&partial));
        assert!(!partial.dominates(&full));
        full.merge(&partial);
        assert_eq!(full.get(a), 5);
        assert_eq!(full.get(b), 3);
    }

    #[test]
    fn serde_round_trip() {
        let mut vv = VersionVector::new();
        vv.observe(Revision::new(7, actor(1)));
        vv.observe(Revision::new(2, actor(2)));
        let json = serde_json::to_string(&vv).unwrap();
        assert_eq!(serde_json::from_str::<VersionVector>(&json).unwrap(), vv);
    }
}
