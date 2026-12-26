//! Visibility restrictions and step-resolved tool sets.

use std::collections::{BTreeMap, BTreeSet};

use pg_agent_core::ToolSpec;

/// Allow/deny mask applied on top of registry authorization.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolRestriction {
    allow: Option<BTreeSet<String>>,
    deny: BTreeSet<String>,
}

impl ToolRestriction {
    pub fn allow(names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allow: Some(names.into_iter().map(Into::into).collect()),
            deny: BTreeSet::new(),
        }
    }

    pub fn deny(names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allow: None,
            deny: names.into_iter().map(Into::into).collect(),
        }
    }

    pub fn with_deny(mut self, names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.deny.extend(names.into_iter().map(Into::into));
        self
    }

    pub fn is_empty(&self) -> bool {
        self.allow.is_none() && self.deny.is_empty()
    }

    pub fn permits(&self, name: &str) -> bool {
        if self.deny.contains(name) {
            return false;
        }
        self.allow
            .as_ref()
            .is_none_or(|allowed| allowed.contains(name))
    }
}

/// Snapshot of tools admitted for one model step. Holds registration
/// generations so disposal or replacement after resolution invalidates calls.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResolvedToolSet {
    specs: Vec<ToolSpec>,
    generations: BTreeMap<String, u64>,
}

impl ResolvedToolSet {
    pub(crate) fn new(specs: Vec<ToolSpec>, generations: BTreeMap<String, u64>) -> Self {
        Self { specs, generations }
    }

    pub fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    pub fn contains(&self, name: &str) -> bool {
        self.generations.contains_key(name)
    }

    pub fn generation(&self, name: &str) -> Option<u64> {
        self.generations.get(name).copied()
    }

    pub fn len(&self) -> usize {
        self.specs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }
}
