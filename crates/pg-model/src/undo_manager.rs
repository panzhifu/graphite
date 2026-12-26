//! Local, per-peer structured undo manager (Loro-style).
//!
//! Local edits and explicitly approved agent edits share a single stack.
//! Remote replay never enters it. Only canvas changes produce compensating
//! OpLog entries. Application receipts remain local to the history slot.

use serde::{Deserialize, Serialize};

use crate::business_history::{BusinessUnit, PendingRecovery};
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

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(transparent)]
struct Slot {
    entry: UndoEntry,
    #[serde(skip)]
    business: Option<Box<BusinessUnit>>,
}

impl Serialize for Slot {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.business.is_some() {
            return Err(serde::ser::Error::custom(
                "local business history requires DocumentSnapshot",
            ));
        }
        self.entry.serialize(serializer)
    }
}

/// Stack of local undo/redo entries. Pure data; the Document drives the actual
/// state changes and OpLog appends when invoking undo/redo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UndoManager {
    #[serde(default = "default_peer")]
    peer: ActorId,
    undo_stack: Vec<Slot>,
    redo_stack: Vec<Slot>,
    #[serde(skip)]
    pub(crate) recovery: Option<Box<PendingRecovery>>,
    #[serde(skip)]
    pub(crate) external_epoch: u64,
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
            recovery: None,
            external_epoch: 0,
            redo_stack: Vec::new(),
            group_start: None,
        }
    }

    pub fn peer(&self) -> ActorId {
        self.peer
    }

    pub fn set_peer(&mut self, peer: ActorId) {
        if self.recovery.is_none() && self.peer != peer {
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
        if self.recovery.is_some() {
            return;
        }
        self.redo_stack.clear();
        if let Some(index) = self.group_start
            && let Some(existing) = self.undo_stack.get_mut(index)
            && existing.business.is_none()
        {
            existing.entry.op_ids.extend(entry.op_ids);
            existing.entry.inverses.extend(entry.inverses);
            return;
        }
        self.undo_stack.push(Slot {
            entry,
            business: None,
        });
    }

    pub fn pending_recovery(&self) -> Option<&PendingRecovery> {
        self.recovery.as_deref()
    }

    fn stack(&self, redo: bool) -> &[Slot] {
        if redo {
            &self.redo_stack
        } else {
            &self.undo_stack
        }
    }

    pub(crate) fn business(&self, redo: bool) -> Option<&BusinessUnit> {
        self.stack(redo).last()?.business.as_deref()
    }

    pub(crate) fn set_business(&mut self, redo: bool, unit: Option<BusinessUnit>) {
        let stack = if redo {
            &mut self.redo_stack
        } else {
            &mut self.undo_stack
        };
        stack.last_mut().expect("history entry exists").business = unit.map(Box::new);
    }

    pub(crate) fn rebind(&mut self, target: &str, old: u64, new: u64) {
        for slot in self.undo_stack.iter_mut().chain(&mut self.redo_stack) {
            if let Some(unit) = &mut slot.business {
                unit.rebind(target, old, new);
            }
        }
    }

    pub(crate) fn check_available(&self) -> Result<(), crate::Conflict> {
        if self.recovery.is_some() {
            return Err(crate::Conflict::Invalid {
                reason: "history requires recovery".into(),
            });
        }
        Ok(())
    }

    pub(crate) fn check_canvas_only(&self, redo: bool) -> Result<(), crate::Conflict> {
        self.check_available()?;
        if self.business(redo).is_some() {
            return Err(crate::Conflict::Invalid {
                reason: "business history handler required".into(),
            });
        }
        Ok(())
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
        self.undo_stack.last().map(|slot| &slot.entry)
    }

    pub(crate) fn redo_entry(&self) -> Option<&UndoEntry> {
        self.redo_stack.last().map(|slot| &slot.entry)
    }

    pub(crate) fn finish_redo(&mut self, inverses: Vec<InverseOp>) -> Option<serde_json::Value> {
        self.redo_stack.last_mut()?.entry.inverses = inverses;
        self.move_redo().map(|entry| entry.custom_state.clone())
    }

    pub(crate) fn finish_undo(&mut self) -> Option<serde_json::Value> {
        self.move_undo().map(|entry| entry.custom_state.clone())
    }

    fn move_undo(&mut self) -> Option<&UndoEntry> {
        let entry = self.undo_stack.pop()?;
        self.group_end();
        self.redo_stack.push(entry);
        self.redo_stack.last().map(|slot| &slot.entry)
    }

    fn move_redo(&mut self) -> Option<&UndoEntry> {
        let entry = self.redo_stack.pop()?;
        self.group_end();
        self.undo_stack.push(entry);
        self.undo_stack.last().map(|slot| &slot.entry)
    }

    pub(crate) fn trim(&mut self, limit: usize) {
        if self.recovery.is_some() {
            return;
        }
        let excess = self.undo_stack.len().saturating_sub(limit);
        self.undo_stack.drain(..excess);
    }

    pub fn pop_undo(&mut self) -> Option<UndoEntry> {
        self.check_canvas_only(false).ok()?;
        self.move_undo().cloned()
    }

    pub fn pop_redo(&mut self) -> Option<UndoEntry> {
        self.check_canvas_only(true).ok()?;
        self.move_redo().cloned()
    }

    pub fn clear(&mut self) {
        if self.recovery.is_some() {
            return;
        }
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
