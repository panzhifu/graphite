//! Command engine: the single entry point through which UI, agents and
//! scripts edit a document.
//!
//! Every transaction is first validated by registered plugins, then checked by
//! the document's ABAC / optimistic-lock layer, and only then committed.

use pg_geometry::Rect;

use crate::{
    Action, Conflict, Document, PluginRegistry, ResolvedCommand, Transaction, ValidationError,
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

pub struct CommandEngine {
    document: Document,
    plugins: PluginRegistry,
}

impl CommandEngine {
    pub fn new(document: Document) -> Self {
        Self {
            document,
            plugins: PluginRegistry::new(),
        }
    }

    pub fn with_plugins(document: Document, plugins: PluginRegistry) -> Self {
        Self { document, plugins }
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    pub fn plugins(&self) -> &PluginRegistry {
        &self.plugins
    }

    pub fn plugins_mut(&mut self) -> &mut PluginRegistry {
        &mut self.plugins
    }

    /// Register all component schemas declared by plugins into the document.
    /// Duplicate or older versions are reported so the caller can react.
    pub fn install_schemas(&mut self) -> Vec<String> {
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
        for command in &transaction.commands {
            self.plugins
                .validate(
                    transaction.actor,
                    action_for(&command.payload),
                    &command.payload,
                )
                .map_err(EngineError::Plugin)?;
        }
        self.document
            .commit(transaction)
            .map_err(EngineError::Document)
    }

    /// Submit a transaction and collect the inverse operations for a history
    /// adapter. Shares the exact same validation path as `submit`.
    pub fn submit_collecting(
        &mut self,
        transaction: Transaction,
    ) -> Result<Vec<crate::InverseOp>, EngineError> {
        for command in &transaction.commands {
            self.plugins
                .validate(
                    transaction.actor,
                    action_for(&command.payload),
                    &command.payload,
                )
                .map_err(EngineError::Plugin)?;
        }
        self.document
            .commit_collecting(transaction)
            .map_err(EngineError::Document)
    }

    /// Check whether a transaction would be accepted without applying it.
    pub fn check(&self, transaction: &Transaction) -> Result<(), EngineError> {
        for command in &transaction.commands {
            self.plugins
                .validate(
                    transaction.actor,
                    action_for(&command.payload),
                    &command.payload,
                )
                .map_err(EngineError::Plugin)?;
        }
        self.document
            .check_transaction(transaction)
            .map_err(EngineError::Document)
    }

    pub fn query_rect(&self, rect: Rect) -> Vec<crate::NodeId> {
        self.document.query_rect(rect)
    }

    pub fn query_kind(&self, kind: crate::KindId) -> Vec<crate::NodeId> {
        self.document.query_kind(kind)
    }
}

fn action_for(command: &ResolvedCommand) -> Action {
    match command {
        ResolvedCommand::AddNode { .. } | ResolvedCommand::AddEdge { .. } => Action::Create,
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
        engine.plugins_mut().register(Box::new(RejectNodeOne));
        let tx = TransactionId::from_u128(1);
        let result = engine.submit(Transaction::new(tx, actor, vec![add_node(tx, actor, 1, 1)]));
        assert!(matches!(result, Err(EngineError::Plugin(_))));
        assert_eq!(engine.document().nodes().len(), 0);
    }

    #[test]
    fn plugin_validation_passes_for_allowed_commands() {
        let (mut engine, actor) = engine_with_editor();
        engine.plugins_mut().register(Box::new(RejectNodeOne));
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
        engine.plugins_mut().register(Box::new(SchemaPlugin));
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
        engine.plugins_mut().register(Box::new(RejectNodeOne));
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
