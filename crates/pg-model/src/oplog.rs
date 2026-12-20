//! Append-only operation log with causal metadata.
//!
//! The OpLog is the source of truth for *history*; the document's visible
//! state (DocState) is a projection of it. Every entry carries the frontiers
//! it depended on, so a replica can tell whether it has seen all causal
//! predecessors before applying an operation.

use serde::{Deserialize, Serialize};

use crate::{Frontiers, OpId, ResolvedCommand, Revision, VersionVector};

/// One immutable operation in the causal DAG.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpEntry {
    pub id: OpId,
    /// The tips that existed when this op was created (its causal parents).
    pub deps: Frontiers,
    pub payload: ResolvedCommand,
}

impl OpEntry {
    pub fn new(id: OpId, deps: Frontiers, payload: ResolvedCommand) -> Self {
        Self { id, deps, payload }
    }

    pub fn from_revision(revision: Revision, deps: Frontiers, payload: ResolvedCommand) -> Self {
        Self::new(OpId::from_revision(revision), deps, payload)
    }
}

/// Append-only log of operations plus the derived causal summary.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OpLog {
    ops: Vec<OpEntry>,
    vv: VersionVector,
    frontiers: Frontiers,
    /// If this is a shallow clone, history before these frontiers is absent.
    shallow_since: Option<Frontiers>,
}

impl OpLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append an operation and advance the version vector / frontiers.
    pub fn append(&mut self, op: OpEntry) {
        self.vv.observe(op.id.to_revision());
        self.frontiers.advance(op.id, op.deps.iter());
        self.ops.push(op);
    }

    pub fn ops(&self) -> &[OpEntry] {
        &self.ops
    }

    pub fn version_vector(&self) -> &VersionVector {
        &self.vv
    }

    pub fn frontiers(&self) -> &Frontiers {
        &self.frontiers
    }

    pub fn shallow_since(&self) -> Option<&Frontiers> {
        self.shallow_since.as_ref()
    }

    pub fn contains(&self, id: OpId) -> bool {
        self.ops.iter().any(|op| op.id == id)
    }

    /// True if all causal parents of `op` are known locally.
    pub fn ready(&self, op: &OpEntry) -> bool {
        op.deps.iter().all(|dep| self.contains(dep))
    }

    /// Operations not yet observed by `vv`, in deterministic order.
    pub fn ops_since(&self, vv: &VersionVector) -> Vec<OpEntry> {
        let mut result: Vec<OpEntry> = self
            .ops
            .iter()
            .filter(|op| !vv.contains(op.id.to_revision()))
            .cloned()
            .collect();
        result.sort_by_key(|op| op.id);
        result
    }

    /// Reorder the log by the same deterministic `(lamport, actor)` order used
    /// by the event log. Called after merging remote events so every peer ends
    /// up with byte-identical histories.
    pub(crate) fn sort_global(&mut self) {
        self.ops.sort_by_key(|op| op.id);
        self.vv = VersionVector::new();
        for op in &self.ops {
            self.vv.observe(op.id.to_revision());
        }
        self.recompute_frontiers();
    }

    /// Rebuild the tip set from the dependency graph: an op is a tip unless
    /// another known op names it as a causal ancestor.
    pub(crate) fn recompute_frontiers(&mut self) {
        use std::collections::BTreeMap;
        let index: BTreeMap<OpId, usize> = self
            .ops
            .iter()
            .enumerate()
            .map(|(position, op)| (op.id, position))
            .collect();
        let mut covered = std::collections::BTreeSet::new();
        let mut stack = Vec::new();
        for op in &self.ops {
            stack.extend(op.deps.iter());
            while let Some(id) = stack.pop() {
                if !covered.insert(id) {
                    continue;
                }
                if let Some(&position) = index.get(&id) {
                    stack.extend(self.ops[position].deps.iter());
                }
            }
        }
        self.frontiers = Frontiers::from_ids(
            self.ops
                .iter()
                .map(|op| op.id)
                .filter(|id| !covered.contains(id)),
        );
    }

    /// Create a shallow clone: drop history before `frontiers`, keeping only
    /// ops that are at or after the cut. The caller is expected to persist the
    /// projected DocState as the shallow root alongside this log.
    pub fn shallow_snapshot(&self, frontiers: &Frontiers) -> Self {
        let keep: Vec<OpEntry> = self
            .ops
            .iter()
            .filter(|op| frontiers.is_tip(op.id))
            .cloned()
            .collect();
        let mut vv = VersionVector::new();
        for op in &keep {
            vv.observe(op.id.to_revision());
        }
        let mut snapshot = Self {
            ops: keep,
            vv,
            frontiers: Frontiers::new(),
            shallow_since: Some(frontiers.clone()),
        };
        snapshot.recompute_frontiers();
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActorId, NodeId, Transform2D};

    fn actor(id: u128) -> ActorId {
        ActorId::from_u128(id)
    }

    fn add_op(lamport: u64, a: ActorId, deps: Frontiers, id: u128) -> OpEntry {
        OpEntry::new(
            OpId::new(lamport, a),
            deps,
            ResolvedCommand::AddNode {
                id: NodeId::from_u128(id),
                kind: crate::KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
            },
        )
    }

    #[test]
    fn append_advances_vv_and_frontiers() {
        let a = actor(1);
        let mut log = OpLog::new();
        let op1 = add_op(1, a, Frontiers::new(), 1);
        log.append(op1.clone());
        assert_eq!(log.version_vector().get(a), 1);
        assert!(log.frontiers().contains(op1.id));

        let op2 = add_op(2, a, Frontiers::from_ids([op1.id]), 2);
        log.append(op2.clone());
        assert_eq!(log.version_vector().get(a), 2);
        assert!(!log.frontiers().is_tip(op1.id));
        assert!(log.frontiers().is_tip(op2.id));
        assert!(!log.frontiers().contains(op1.id)); // causally covered by op2
    }

    #[test]
    fn sort_global_recomputes_concurrent_dag_tips() {
        let (a, b, c) = (actor(1), actor(2), actor(3));
        let root = add_op(1, a, Frontiers::new(), 1);
        let left = add_op(2, b, Frontiers::from_ids([root.id]), 2);
        let right = add_op(2, c, Frontiers::from_ids([root.id]), 3);
        let merge = add_op(3, a, Frontiers::from_ids([left.id, right.id]), 4);

        let mut log = OpLog::new();
        // Append out of topological order; sort_global must rebuild the same
        // true tips from the dependency graph.
        log.append(merge.clone());
        log.append(left.clone());
        log.append(right.clone());
        log.append(root.clone());
        log.sort_global();

        assert_eq!(log.frontiers().len(), 1);
        assert!(log.frontiers().is_tip(merge.id));

        let mut branch = OpLog::new();
        branch.append(root);
        branch.append(left.clone());
        branch.append(right.clone());
        assert_eq!(branch.frontiers().len(), 2);
        assert!(branch.frontiers().is_tip(left.id));
        assert!(branch.frontiers().is_tip(right.id));
    }

    #[test]
    fn ops_since_returns_only_missing_ops() {
        let (a, b) = (actor(1), actor(2));
        let mut log = OpLog::new();
        let op1 = add_op(1, a, Frontiers::new(), 1);
        let op2 = add_op(1, b, Frontiers::new(), 2);
        log.append(op1.clone());
        log.append(op2.clone());

        let mut seen = VersionVector::new();
        seen.observe(op1.id.to_revision());
        let missing = log.ops_since(&seen);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].id, op2.id);
    }

    #[test]
    fn ready_checks_causal_dependencies() {
        let a = actor(1);
        let op1 = add_op(1, a, Frontiers::new(), 1);
        let op2 = add_op(2, a, Frontiers::from_ids([op1.id]), 2);
        let mut log = OpLog::new();
        assert!(!log.ready(&op2)); // parent missing
        log.append(op1);
        assert!(log.ready(&op2));
    }

    #[test]
    fn shallow_snapshot_keeps_only_tip_ops() {
        let a = actor(1);
        let mut log = OpLog::new();
        let op1 = add_op(1, a, Frontiers::new(), 1);
        let op2 = add_op(2, a, Frontiers::from_ids([op1.id]), 2);
        log.append(op1);
        log.append(op2.clone());

        let shallow = log.shallow_snapshot(&Frontiers::from_ids([op2.id]));
        assert_eq!(shallow.ops().len(), 1);
        assert_eq!(shallow.ops()[0].id, op2.id);
        assert!(shallow.shallow_since().is_some());
        assert_eq!(shallow.version_vector().get(a), 2);
    }
}
