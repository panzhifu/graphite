//! Command engine: the single entry point through which UI, agents and
//! scripts edit a document.
//!
//! Every transaction is first validated by registered plugins, then checked by
//! the document's ABAC / optimistic-lock layer, and only then committed.

use std::sync::Arc;

use pg_error::AppResult;
use pg_geometry::Rect;

use crate::{
    Action, ActorId, Conflict, Document, PluginRegistry, ResolvedCommand, Transaction,
    ValidationError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    Plugin(ValidationError),
    Document(Conflict),
}

impl From<Conflict> for EngineError {
    fn from(error: Conflict) -> Self {
        Self::Document(error)
    }
}

/// A transaction applied by the engine and queued for history integration.
#[derive(Debug, Clone, PartialEq)]
pub struct CommittedEdit {
    pub transaction: Transaction,
}

pub struct CommandEngine {
    pub(crate) document: Document,
    plugins: Arc<PluginRegistry>,
}

impl std::fmt::Debug for CommandEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandEngine")
            .field("document", &self.document)
            .finish_non_exhaustive()
    }
}

impl std::ops::Deref for CommandEngine {
    type Target = Document;
    fn deref(&self) -> &Self::Target {
        &self.document
    }
}

impl CommandEngine {
    pub fn new(document: Document) -> Self {
        Self::with_plugins(document, Arc::new(PluginRegistry::new()))
    }

    pub fn with_plugins(document: Document, plugins: Arc<PluginRegistry>) -> Self {
        Self { document, plugins }
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn plugins(&self) -> &PluginRegistry {
        &self.plugins
    }

    pub fn plugins_arc(&self) -> &Arc<PluginRegistry> {
        &self.plugins
    }

    #[cfg(test)]
    pub(crate) fn plugins_arc_mut(&mut self) -> &mut Arc<PluginRegistry> {
        &mut self.plugins
    }

    pub fn replace_plugins(&mut self, plugins: Arc<PluginRegistry>) {
        self.plugins = plugins;
    }

    /// Replace the whole document (project load, tab switch, or reset). This
    /// is a host lifecycle operation, not a canvas edit: it intentionally does
    /// not go through command validation or the undo stack.
    pub fn replace_document(&mut self, document: Document) -> Document {
        std::mem::replace(&mut self.document, document)
    }

    /// Register a principal before submitting transactions from that actor.
    pub fn register_principal(&mut self, principal: crate::Principal) {
        self.document.register_principal(principal);
    }

    /// Mutate ABAC policies during setup (project init / tests). Runtime
    /// command validation still goes through [`Self::submit`].
    pub fn policies_mut(&mut self) -> &mut crate::PolicySet {
        self.document.policies_mut()
    }

    /// Read ABAC policies.
    pub fn policies(&self) -> &crate::PolicySet {
        self.document.policies()
    }

    /// Set the local history owner (project initialization / tab switch).
    pub fn set_local_actor(&mut self, actor: ActorId) {
        self.document.set_local_actor(actor);
    }

    /// Store an imported asset bytes before commands reference its `AssetRef`.
    pub fn put_asset(&mut self, mime: &str, bytes: &[u8]) -> crate::AssetRef {
        self.document.assets_mut().put(mime, bytes)
    }

    /// Register plugin component schemas on the current document.
    /// Duplicate or older versions are reported so the caller can react.
    pub fn install_schemas(&mut self) -> Vec<pg_error::AppError> {
        let schemas = self.plugins.component_schemas();
        let mut errors = Vec::new();
        for schema in schemas {
            if let Err(error) = self.document.components_mut().register(schema) {
                errors.push(error);
            }
        }
        errors
    }

    /// Submit a transaction. Plugin validation happens for every command
    /// before the document layer sees the transaction.
    pub fn submit(&mut self, transaction: Transaction) -> Result<(), EngineError> {
        self.validate_plugins(&transaction)?;
        self.document
            .commit_collecting(transaction)
            .map_err(EngineError::Document)?;
        Ok(())
    }

    /// Submit a transaction through the same plugin validation as `submit`,
    /// but let the history adapter record it instead of queueing an edit.
    pub fn submit_silent(&mut self, transaction: Transaction) -> Result<(), EngineError> {
        self.validate_plugins(&transaction)?;
        self.document
            .commit_silent(transaction)
            .map_err(EngineError::Document)
    }

    /// Submit a transaction approved by the local actor on behalf of an agent.
    /// The author stays the agent, while the local undo stack owns the edit.
    pub fn submit_approved_agent_silent(
        &mut self,
        approver: ActorId,
        transaction: Transaction,
    ) -> Result<(), EngineError> {
        self.validate_plugins(&transaction)?;
        self.document
            .commit_approved_agent_silent(approver, transaction)
            .map_err(EngineError::Document)
    }

    /// Check whether a transaction would be accepted without applying it.
    pub fn check(&self, transaction: &Transaction) -> Result<(), EngineError> {
        self.validate_plugins(transaction)?;
        self.document
            .check_transaction(transaction)
            .map_err(EngineError::Document)
    }

    /// Replay undo through the document's own history cursor.
    pub fn undo(&mut self) -> Result<Option<serde_json::Value>, Conflict> {
        self.document.undo_via_manager()
    }

    /// Undo the most recent local transaction, returning its id.
    pub fn undo_last(&mut self) -> Result<crate::TransactionId, Conflict> {
        self.document.undo_last()
    }

    /// Replay redo through the document's own history cursor.
    pub fn redo(&mut self) -> Result<Option<serde_json::Value>, Conflict> {
        self.document.redo_via_manager()
    }

    /// Take edits queued by transactions submitted through this engine.
    pub fn drain_pending_edits(&mut self) -> Vec<CommittedEdit> {
        self.document.drain_pending_edits()
    }

    /// Trim the local undo stack to a maximum number of entries.
    pub fn trim_history(&mut self, limit: usize) {
        self.document.trim_history(limit);
    }

    /// Allocate the next revision for an actor from the document clock.
    pub fn revision_for(&mut self, actor: ActorId) -> crate::Revision {
        self.document.revision_for(actor)
    }

    /// Apply a remote change set. Remote events were authorized at the origin
    /// and never enter the local undo stack.
    pub fn apply_changes(&mut self, changes: &crate::ChangeSet) -> AppResult<usize> {
        self.document.apply_changes(changes)
    }

    pub fn apply_changes_vv(
        &mut self,
        changes: &crate::ChangeSet,
    ) -> AppResult<crate::sync::ApplyReport> {
        self.document.apply_changes_vv(changes)
    }

    pub fn query_rect(&self, rect: Rect) -> Vec<crate::NodeId> {
        self.document.query_rect(rect)
    }

    pub fn query_kind(&self, kind: crate::KindId) -> Vec<crate::NodeId> {
        self.document.query_kind(kind)
    }

    fn validate_plugins(&self, transaction: &Transaction) -> Result<(), EngineError> {
        for command in &transaction.commands {
            self.plugins
                .validate(
                    transaction.actor,
                    action_for(&command.payload),
                    &command.payload,
                )
                .map_err(EngineError::Plugin)?;
        }
        Ok(())
    }
}

fn action_for(command: &ResolvedCommand) -> Action {
    match command {
        ResolvedCommand::AddNode { .. }
        | ResolvedCommand::AddEdge { .. }
        | ResolvedCommand::ConnectPorts { .. } => Action::Create,
        ResolvedCommand::RemoveNode { .. } | ResolvedCommand::RemoveEdge { .. } => Action::Delete,
        _ => Action::Write,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, ActorId, AttrValue, Attributes, Command, ComponentId, ComponentSchema, Decision,
        DocumentId, EventId, FieldDef, FieldType, KindId, NodeId, Plugin, Policy, Principal,
        PrincipalKind, Revision, TransactionId, Transform2D,
    };

    fn engine_with_editor() -> (CommandEngine, ActorId) {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::User);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write, Action::Delete],
        });
        (CommandEngine::new(document), actor)
    }

    fn command(tx: TransactionId, actor: ActorId, seq: u64, payload: ResolvedCommand) -> Command {
        Command::new(
            EventId::new(),
            tx,
            actor,
            Revision::new(seq, actor),
            vec![],
            payload,
        )
    }

    fn add_node(tx: TransactionId, actor: ActorId, seq: u64, id: u128) -> Command {
        command(
            tx,
            actor,
            seq,
            ResolvedCommand::AddNode {
                id: NodeId::from_u128(id),
                kind: KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::identity(),
            },
        )
    }

    struct RejectNodeOne;
    impl Plugin for RejectNodeOne {
        fn id(&self) -> &str {
            "reject-node-one"
        }
        fn node_kinds(&self) -> Vec<KindId> {
            vec![]
        }
        fn component_schemas(&self) -> Vec<ComponentSchema> {
            vec![]
        }
        fn validate(
            &self,
            _actor: ActorId,
            _action: Action,
            command: &ResolvedCommand,
        ) -> Result<(), ValidationError> {
            match command {
                ResolvedCommand::AddNode { id, .. } if *id == NodeId::from_u128(1) => {
                    Err(ValidationError {
                        reason: "node one is reserved".into(),
                    })
                }
                _ => Ok(()),
            }
        }
    }

    #[test]
    fn plugin_can_reject_a_transaction() {
        let (mut engine, actor) = engine_with_editor();
        Arc::get_mut(engine.plugins_arc_mut())
            .unwrap()
            .register(Box::new(RejectNodeOne));
        let tx = TransactionId::from_u128(1);
        let result = engine.submit(Transaction::new(tx, actor, vec![add_node(tx, actor, 1, 1)]));
        assert!(matches!(result, Err(EngineError::Plugin(_))));
        assert_eq!(engine.document().nodes().len(), 0);
    }

    #[test]
    fn plugin_validation_passes_for_allowed_commands() {
        let (mut engine, actor) = engine_with_editor();
        Arc::get_mut(engine.plugins_arc_mut())
            .unwrap()
            .register(Box::new(RejectNodeOne));
        let tx = TransactionId::from_u128(2);
        engine
            .submit(Transaction::new(tx, actor, vec![add_node(tx, actor, 1, 2)]))
            .unwrap();
        assert_eq!(engine.document().nodes().len(), 1);
    }

    #[test]
    fn install_schemas_registers_plugin_components() {
        struct SchemaPlugin;
        impl Plugin for SchemaPlugin {
            fn id(&self) -> &str {
                "schema"
            }
            fn node_kinds(&self) -> Vec<KindId> {
                vec![]
            }
            fn component_schemas(&self) -> Vec<ComponentSchema> {
                vec![ComponentSchema {
                    id: ComponentId::from_u128(7),
                    kind: KindId::from_u128(1),
                    version: 1,
                    fields: vec![FieldDef {
                        name: "label".into(),
                        field_type: FieldType::Str,
                        required: true,
                    }],
                }]
            }
        }

        let (mut engine, _actor) = engine_with_editor();
        Arc::get_mut(engine.plugins_arc_mut())
            .unwrap()
            .register(Box::new(SchemaPlugin));
        assert!(engine.install_schemas().is_empty());
        assert!(
            engine
                .document()
                .components()
                .schema(ComponentId::from_u128(7))
                .is_some()
        );
    }

    #[test]
    fn check_does_not_mutate_document() {
        let (mut engine, actor) = engine_with_editor();
        Arc::get_mut(engine.plugins_arc_mut())
            .unwrap()
            .register(Box::new(RejectNodeOne));
        let tx = TransactionId::from_u128(3);
        assert!(
            engine
                .check(&Transaction::new(
                    tx,
                    actor,
                    vec![add_node(tx, actor, 1, 2)]
                ))
                .is_ok()
        );
        assert_eq!(engine.document().nodes().len(), 0);
    }
}
