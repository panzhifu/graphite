use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

use crate::{Conflict, Document, NodeId, ResolvedCommand};

#[derive(Debug, Default)]
pub struct NodeVisibility {
    pub hidden: BTreeSet<NodeId>,
    pub collapsed: BTreeSet<NodeId>,
}

/// Registered by the host after loading. Edge checks must be deterministic
/// across transaction staging and replay. Visibility depends on topology and flags,
/// never on preview positions or on visibility queries themselves.
pub trait DocumentRules: std::fmt::Debug + Send + Sync {
    fn visibility(&self, document: &Document) -> NodeVisibility;
    fn validate_edge(&self, document: &Document, command: &ResolvedCommand)
    -> Result<(), Conflict>;
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RuntimeRules {
    rules: Option<&'static dyn DocumentRules>,
    visibility: OnceLock<Arc<NodeVisibility>>,
}

impl PartialEq for RuntimeRules {
    fn eq(&self, _: &Self) -> bool {
        // Document equality compares persistent data, independent of the host.
        true
    }
}

impl Document {
    pub fn with_rules(mut self, rules: &'static dyn DocumentRules) -> Self {
        self.state.runtime = RuntimeRules {
            rules: Some(rules),
            ..Default::default()
        };
        self
    }

    pub(crate) fn has_rules(&self) -> bool {
        self.state.runtime.rules.is_some()
    }

    pub fn visibility(&self) -> &NodeVisibility {
        let runtime = &self.state.runtime;
        runtime.visibility.get_or_init(|| {
            Arc::new(
                runtime
                    .rules
                    .map(|rules| rules.visibility(self))
                    .unwrap_or_default(),
            )
        })
    }

    pub(crate) fn invalidate_visibility(&mut self) {
        self.state.runtime.visibility.take();
    }

    pub(crate) fn check_edge_rules(&self, command: &ResolvedCommand) -> Result<(), Conflict> {
        if let Some(rules) = self.state.runtime.rules
            && matches!(
                command,
                ResolvedCommand::AddEdge { .. }
                    | ResolvedCommand::ConnectPorts { .. }
                    | ResolvedCommand::ReconnectPorts { .. }
            )
        {
            rules.validate_edge(self, command)?;
        }
        Ok(())
    }
}
