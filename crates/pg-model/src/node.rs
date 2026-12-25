use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Attributes, Revision, Transform2D};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeFlags(u32);

impl NodeFlags {
    pub const NONE: Self = Self(0);
    pub const HIDDEN: Self = Self(1 << 0);
    pub const LOCKED: Self = Self(1 << 1);
    pub const COLLAPSED: Self = Self(1 << 2);

    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub fn contains(self, flag: Self) -> bool {
        self.0 & flag.0 != 0
    }

    pub fn set(&mut self, flag: Self) {
        self.0 |= flag.0;
    }

    pub fn clear(&mut self, flag: Self) {
        self.0 &= !flag.0;
    }

    pub fn bits(self) -> u32 {
        self.0
    }
}

impl Default for NodeFlags {
    fn default() -> Self {
        Self::NONE
    }
}

/// How a node derives its size. `Auto` fits the size to its text content;
/// `Manual` keeps an explicit size. Serialized with a default so older
/// documents (which predate this field) still load as `Auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SizeAdjust {
    #[default]
    Auto,
    Manual,
}

/// Opaque application bytes. The schema version is independent of the optimistic node version.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeContent {
    pub version: u32,
    pub data: Vec<u8>,
}

impl NodeContent {
    pub fn new(version: u32, data: Vec<u8>) -> Self {
        Self { version, data }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub kind: crate::KindId,
    pub parent: Option<crate::NodeId>,
    pub children: Vec<crate::NodeId>,
    pub transform: Transform2D,
    pub flags: NodeFlags,
    pub attributes: Attributes,
    pub revision: Revision,
    #[serde(default)]
    pub size_adjust: SizeAdjust,
    #[serde(default, deserialize_with = "crate::snapshot::node_content")]
    pub content: NodeContent,
}

impl Node {
    pub fn new(kind: crate::KindId, transform: Transform2D, revision: Revision) -> Self {
        Self {
            kind,
            parent: None,
            children: Vec::new(),
            transform,
            flags: NodeFlags::NONE,
            attributes: Attributes::new(),
            revision,
            size_adjust: SizeAdjust::default(),
            content: NodeContent::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeFlags(u32);

impl EdgeFlags {
    pub const NONE: Self = Self(0);
    pub const HIDDEN: Self = Self(1 << 0);

    pub fn contains(self, flag: Self) -> bool {
        self.0 & flag.0 != 0
    }

    pub fn bits(self) -> u32 {
        self.0
    }
}

impl Default for EdgeFlags {
    fn default() -> Self {
        Self::NONE
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub kind: crate::KindId,
    pub source: crate::NodeId,
    pub target: crate::NodeId,
    pub flags: EdgeFlags,
    pub attributes: Attributes,
    pub revision: Revision,
}

/// Any typed UUID ID can key an arena.
pub trait ArenaKey {
    fn key(self) -> u128;
}

macro_rules! impl_arena_key {
    ($($ty:ty),* $(,)?) => {
        $(impl ArenaKey for $ty {
            fn key(self) -> u128 {
                self.get().as_u128()
            }
        })*
    };
}

impl_arena_key!(crate::NodeId, crate::EdgeId);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arena<T> {
    slots: BTreeMap<u128, T>,
}

impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self {
            slots: BTreeMap::new(),
        }
    }
}

impl<T> Arena<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert<K: ArenaKey>(&mut self, id: K, value: T) -> Option<T> {
        self.slots.insert(id.key(), value)
    }

    pub fn get<K: ArenaKey>(&self, id: K) -> Option<&T> {
        self.slots.get(&id.key())
    }

    pub fn get_mut<K: ArenaKey>(&mut self, id: K) -> Option<&mut T> {
        self.slots.get_mut(&id.key())
    }

    pub fn remove<K: ArenaKey>(&mut self, id: K) -> Option<T> {
        self.slots.remove(&id.key())
    }

    pub fn contains<K: ArenaKey>(&self, id: K) -> bool {
        self.slots.contains_key(&id.key())
    }

    pub fn retain<F: FnMut(&u128, &mut T) -> bool>(&mut self, mut f: F) {
        self.slots.retain(|key, value| f(key, value));
    }

    pub fn iter(&self) -> impl Iterator<Item = (&u128, &T)> {
        self.slots.iter()
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}
