//! Local, per-peer structured undo manager (Loro-style).
//!
//! Local edits and explicitly approved agent edits share a single stack.
//! Remote replay never enters it. Undo is performed by appending
//! a compensating operation to the OpLog — history is never physically
//! truncated — so the undo itself is observable by collaborators.

use serde::{Deserialize, Serialize};

use crate::{ActorId, InverseOp, OpId, TransactionId};

/// One undoable unit: the ops it produced and their inverses, plus optional
/// UI state (cursor/selection) captured by the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UndoEntry {
    pub transaction: TransactionId,
    pub op_ids: Vec<OpId>,
    pub inverses: Vec<InverseOp>,
    #[serde(default)]
    pub custom_state: serde_json::Value,
}

impl UndoEntry {
    pub fn new(transaction: TransactionId, op_ids: Vec<OpId>, inverses: Vec<InverseOp>) -> Self {
        Self {
            transaction,
            op_ids,
            inverses,
            custom_state: serde_json::Value::Null,
        }
    }

    pub fn with_custom_state(mut self, state: serde_json::Value) -> Self {
        self.custom_state = state;
        self
    }
}

/// Stack of local undo/redo entries. Pure data; the Document drives the actual
/// state changes and OpLog appends when invoking undo/redo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UndoManager {
    #[serde(default = "default_peer")]
    peer: ActorId,
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
    /// When Some(n), subsequent pushes merge into the entry at index n.
    group_start: Option<usize>,
}

fn default_peer() -> ActorId {
    ActorId::from_u128(0)
}

impl Default for UndoManager {
    fn default() -> Self {
        Self::new(default_peer())
    }
}

impl UndoManager {
    pub fn new(peer: ActorId) -> Self {
        Self {
            peer,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            group_start: None,
        }
    }

    pub fn peer(&self) -> ActorId {
        self.peer
    }

    pub fn set_peer(&mut self, peer: ActorId) {
        if self.peer != peer {
            // A new peer gets a fresh stack (Loro semantics).
            self.peer = peer;
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.group_start = None;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn is_empty(&self) -> bool {
        self.undo_stack.is_empty()
    }

    /// Push a completed unit of local work. New work clears the redo branch.
    pub fn push(&mut self, entry: UndoEntry) {
        self.redo_stack.clear();
        if let Some(index) = self.group_start
            && let Some(existing) = self.undo_stack.get_mut(index)
        {
            existing.op_ids.extend(entry.op_ids);
            existing.inverses.extend(entry.inverses);
            return;
        }
        self.undo_stack.push(entry);
    }

    /// Begin grouping subsequent pushes into one undo step.
    pub fn group_start(&mut self) {
        if self.group_start.is_none() {
            self.group_start = Some(self.undo_stack.len().saturating_sub(1));
        }
    }

    pub fn group_end(&mut self) {
        self.group_start = None;
    }

    pub(crate) fn undo_entry(&self) -> Option<&UndoEntry> {
        self.undo_stack.last()
    }

    pub(crate) fn redo_entry(&self) -> Option<&UndoEntry> {
        self.redo_stack.last()
    }

    pub(crate) fn finish_redo(&mut self, inverses: Vec<InverseOp>) -> Option<serde_json::Value> {
        self.redo_stack.last_mut()?.inverses = inverses;
        self.move_redo().map(|entry| entry.custom_state.clone())
    }

    pub(crate) fn finish_undo(&mut self) -> Option<serde_json::Value> {
        self.move_undo().map(|entry| entry.custom_state.clone())
    }

    fn move_undo(&mut self) -> Option<&UndoEntry> {
        let entry = self.undo_stack.pop()?;
        self.group_end();
        self.redo_stack.push(entry);
        self.redo_stack.last()
    }

    fn move_redo(&mut self) -> Option<&UndoEntry> {
        let entry = self.redo_stack.pop()?;
        self.group_end();
        self.undo_stack.push(entry);
        self.undo_stack.last()
    }

    pub(crate) fn trim(&mut self, limit: usize) {
        let excess = self.undo_stack.len().saturating_sub(limit);
        self.undo_stack.drain(..excess);
    }

    pub fn pop_undo(&mut self) -> Option<UndoEntry> {
        self.move_undo().cloned()
    }

    pub fn pop_redo(&mut self) -> Option<UndoEntry> {
        self.move_redo().cloned()
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.group_start = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_pop_and_redo_branch() {
        let mut m = UndoManager::new(ActorId::from_u128(1));
        let e = UndoEntry::new(TransactionId::from_u128(1), vec![], vec![]);
        m.push(e.clone());
        assert!(m.can_undo());
        let popped = m.pop_undo().unwrap();
        assert_eq!(popped, e);
        assert!(!m.can_undo());
        assert!(m.can_redo());
        let redone = m.pop_redo().unwrap();
        assert_eq!(redone, e);
        assert!(m.can_undo());
    }

    #[test]
    fn new_push_clears_redo() {
        let mut m = UndoManager::new(ActorId::from_u128(1));
        m.push(UndoEntry::new(TransactionId::from_u128(1), vec![], vec![]));
        m.pop_undo();
        assert!(m.can_redo());
        m.push(UndoEntry::new(TransactionId::from_u128(1), vec![], vec![]));
        assert!(!m.can_redo());
    }

    #[test]
    fn grouping_merges_entries() {
        let mut m = UndoManager::new(ActorId::from_u128(1));
        m.push(UndoEntry::new(TransactionId::from_u128(1), vec![], vec![]));
        m.group_start();
        m.push(UndoEntry::new(TransactionId::from_u128(1), vec![], vec![]));
        m.push(UndoEntry::new(TransactionId::from_u128(1), vec![], vec![]));
        m.group_end();
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn peer_change_resets_stack() {
        let mut m = UndoManager::new(ActorId::from_u128(1));
        m.push(UndoEntry::new(TransactionId::from_u128(1), vec![], vec![]));
        m.set_peer(ActorId::from_u128(2));
        assert!(!m.can_undo());
    }
}
