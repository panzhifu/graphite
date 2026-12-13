//! RGA-style CRDT text buffer.
//!
//! Every character has a globally unique, totally ordered id. Insertions are
//! anchored to the character that precedes them; concurrent insertions at the
//! same anchor are ordered by descending id, so every replica converges to the
//! same string without a central authority.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{ActorId, Revision};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CharId {
    pub lamport: u64,
    pub actor: ActorId,
}

impl CharId {
    pub fn new(revision: Revision) -> Self {
        Self {
            lamport: revision.lamport(),
            actor: revision.peer(),
        }
    }
}

impl std::fmt::Display for CharId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.lamport, self.actor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOp {
    Insert {
        id: CharId,
        after: Option<CharId>,
        value: char,
    },
    Delete {
        target: CharId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CharNode {
    id: CharId,
    value: char,
    after: Option<CharId>,
    children: BTreeSet<CharId>,
    deleted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextBuffer {
    #[serde(with = "node_map")]
    nodes: BTreeMap<CharId, CharNode>,
    roots: BTreeSet<CharId>,
    pending: Vec<TextOp>,
}

/// JSON object keys must be strings, and `CharId` is a struct. Store the map
/// as a plain array on the wire while keeping efficient lookups in memory.
mod node_map {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S>(
        nodes: &BTreeMap<CharId, CharNode>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<(&CharId, &CharNode)> = nodes.iter().collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<BTreeMap<CharId, CharNode>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries: Vec<(CharId, CharNode)> = Vec::deserialize(deserializer)?;
        Ok(entries.into_iter().collect())
    }
}

impl TextBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.nodes.values().filter(|node| !node.deleted).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Apply an operation. Returns true if it was applied now, false if it is
    /// waiting for its anchor to arrive (buffered in `pending`).
    pub fn apply(&mut self, op: TextOp) -> bool {
        match op {
            TextOp::Insert { id, after, value } => {
                if self.nodes.contains_key(&id) {
                    return true;
                }
                if let Some(anchor) = after
                    && !self.nodes.contains_key(&anchor)
                {
                    self.pending.push(TextOp::Insert { id, after, value });
                    return false;
                }
                let node = CharNode {
                    id,
                    value,
                    after,
                    children: BTreeSet::new(),
                    deleted: false,
                };
                self.nodes.insert(id, node);
                match after {
                    Some(anchor) => {
                        if let Some(parent) = self.nodes.get_mut(&anchor) {
                            parent.children.insert(id);
                        }
                    }
                    None => {
                        self.roots.insert(id);
                    }
                }
                self.flush_pending();
                true
            }
            TextOp::Delete { target } => {
                if let Some(node) = self.nodes.get_mut(&target) {
                    node.deleted = true;
                    true
                } else {
                    self.pending.push(TextOp::Delete { target });
                    false
                }
            }
        }
    }

    fn flush_pending(&mut self) {
        loop {
            let ready = self.pending.iter().position(|op| match op {
                TextOp::Insert {
                    after: Some(anchor),
                    ..
                } => self.nodes.contains_key(anchor),
                TextOp::Insert { after: None, .. } => true,
                TextOp::Delete { target } => self.nodes.contains_key(target),
            });
            match ready {
                Some(index) => {
                    let op = self.pending.remove(index);
                    self.apply(op);
                }
                None => break,
            }
        }
    }

    /// Characters in visible order. RGA orders siblings by descending id.
    pub fn chars(&self) -> Vec<char> {
        let mut result = Vec::new();
        let mut stack: Vec<CharId> = self.roots.iter().copied().rev().collect();
        while let Some(id) = stack.pop() {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            if !node.deleted {
                result.push(node.value);
            }
            let mut children: Vec<CharId> = node.children.iter().copied().collect();
            children.sort_unstable();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
        result
    }

    pub fn contains(&self, id: CharId) -> bool {
        self.nodes.contains_key(&id)
    }

    /// Characters in visible order paired with their ids, skipping tombstones.
    /// Callers that need to build delete or anchored-insert operations use this;
    /// [`TextBuffer::chars`] only yields values.
    pub fn live_chars(&self) -> Vec<(CharId, char)> {
        let mut result = Vec::new();
        let mut stack: Vec<CharId> = self.roots.iter().copied().rev().collect();
        while let Some(id) = stack.pop() {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            if !node.deleted {
                result.push((id, node.value));
            }
            let mut children: Vec<CharId> = node.children.iter().copied().collect();
            children.sort_unstable();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
        result
    }

    pub fn is_deleted(&self, id: CharId) -> bool {
        self.nodes.get(&id).is_some_and(|node| node.deleted)
    }

    /// Generate insert operations for a string starting after `anchor`.
    pub fn insert_ops(
        &mut self,
        text: &str,
        anchor: Option<CharId>,
        revision: Revision,
    ) -> Vec<TextOp> {
        let mut ops = Vec::new();
        let mut previous = anchor;
        for (lamport, value) in (revision.lamport()..).zip(text.chars()) {
            let id = CharId {
                lamport,
                actor: revision.peer(),
            };
            let op = TextOp::Insert {
                id,
                after: previous,
                value,
            };
            self.apply(op.clone());
            ops.push(op);
            previous = Some(id);
        }
        ops
    }

    pub fn delete_op(&mut self, target: CharId) -> TextOp {
        self.apply(TextOp::Delete { target });
        TextOp::Delete { target }
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn merge(&mut self, ops: &[TextOp]) {
        for op in ops {
            self.apply(op.clone());
        }
    }
}

impl std::fmt::Display for TextBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for value in self.chars() {
            write!(f, "{value}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ActorId;

    fn char_id(lamport: u64, actor: u128) -> CharId {
        CharId {
            lamport,
            actor: ActorId::from_u128(actor),
        }
    }

    #[test]
    fn sequential_inserts_form_a_string() {
        let mut buffer = TextBuffer::new();
        let revision = Revision::new(1, ActorId::from_u128(1));
        buffer.insert_ops("abc", None, revision);
        assert_eq!(buffer.to_string(), "abc");
    }

    #[test]
    fn delete_tombstones_characters() {
        let mut buffer = TextBuffer::new();
        let ops = buffer.insert_ops("abc", None, Revision::new(1, ActorId::from_u128(1)));
        let target = match &ops[1] {
            TextOp::Insert { id, .. } => *id,
            _ => unreachable!(),
        };
        buffer.delete_op(target);
        assert_eq!(buffer.to_string(), "ac");
    }

    #[test]
    fn concurrent_inserts_at_same_anchor_converge() {
        let mut left = TextBuffer::new();
        let mut right = TextBuffer::new();
        let anchor = char_id(1, 9);
        let insert = TextOp::Insert {
            id: anchor,
            after: None,
            value: 'x',
        };
        left.apply(insert.clone());
        right.apply(insert);

        let a = TextOp::Insert {
            id: char_id(2, 1),
            after: Some(anchor),
            value: 'a',
        };
        let b = TextOp::Insert {
            id: char_id(2, 2),
            after: Some(anchor),
            value: 'b',
        };
        left.apply(a.clone());
        left.apply(b.clone());
        right.apply(b);
        right.apply(a);

        assert_eq!(left.to_string(), right.to_string());
    }

    #[test]
    fn out_of_order_ops_are_buffered_and_replayed() {
        let mut buffer = TextBuffer::new();
        let anchor = char_id(1, 1);
        let late = TextOp::Insert {
            id: char_id(3, 1),
            after: Some(anchor),
            value: 'b',
        };
        let early = TextOp::Insert {
            id: anchor,
            after: None,
            value: 'a',
        };

        assert!(!buffer.apply(late));
        assert_eq!(buffer.pending_count(), 1);
        assert!(buffer.apply(early));
        assert_eq!(buffer.to_string(), "ab");
        assert_eq!(buffer.pending_count(), 0);
    }

    #[test]
    fn merged_buffers_are_byte_identical() {
        let mut base = TextBuffer::new();
        base.insert_ops("hello", None, Revision::new(1, ActorId::from_u128(1)));

        let mut left = base.clone();
        let mut right = base.clone();
        let left_ops = left.insert_ops(
            " L",
            Some(char_id(5, 1)),
            Revision::new(6, ActorId::from_u128(1)),
        );
        let right_ops = right.insert_ops(
            " R",
            Some(char_id(5, 1)),
            Revision::new(6, ActorId::from_u128(2)),
        );

        left.merge(&right_ops);
        right.merge(&left_ops);
        assert_eq!(left, right);
    }
}
