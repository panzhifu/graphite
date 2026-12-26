//! Reusable canvas operations.
//!
//! An operation is the single implementation behind every entry point that
//! expresses the same intent. It plans commands against a read-only document
//! snapshot; the host still submits them through `CommandEngine`, so plugin
//! validation, ABAC, events and document history remain unchanged.

use std::collections::BTreeMap;

use pg_error::{AppError, AppResult, ErrorCode, StructuredError};

use crate::{
    Action, ActorId, Document, DocumentId, NodeId, OperationId, Point2D, ReadSet, ResolvedCommand,
    Transform2D,
};

/// Stable operation identifier for moving a node.
pub const MOVE_NODE: &str = "canvas.move_node";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveNodeRequest {
    pub operation_id: OperationId,
    pub document_id: DocumentId,
    pub node_id: NodeId,
    /// Version captured before the user confirms the move. The kernel also
    /// validates the `ReadSet` carried by the resulting command.
    pub expected_version: u64,
    pub target: Point2D,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MoveNodePlan {
    pub operation_id: OperationId,
    pub document_id: DocumentId,
    pub node_id: NodeId,
    pub expected_version: u64,
    pub from: Transform2D,
    pub to: Transform2D,
    pub read_set: ReadSet,
    pub command: ResolvedCommand,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MoveNodeOutcome {
    Unchanged {
        operation_id: OperationId,
        node_id: NodeId,
    },
    Planned(Box<MoveNodePlan>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveNodeError {
    WrongDocument {
        expected: DocumentId,
        actual: DocumentId,
    },
    UnknownNode(NodeId),
    UnknownActor(ActorId),
    PermissionDenied {
        actor: ActorId,
        node: NodeId,
    },
    StaleVersion {
        node: NodeId,
        expected: u64,
        actual: u64,
    },
}

impl std::fmt::Display for MoveNodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongDocument { expected, actual } => {
                write!(f, "document {actual} does not match expected {expected}")
            }
            Self::UnknownNode(node) => write!(f, "unknown node: {node}"),
            Self::UnknownActor(actor) => write!(f, "unknown actor: {actor}"),
            Self::PermissionDenied { actor, node } => {
                write!(f, "actor {actor} is not allowed to write node {node}")
            }
            Self::StaleVersion {
                node,
                expected,
                actual,
            } => write!(
                f,
                "node {node} version mismatch: expected {expected}, got {actual}"
            ),
        }
    }
}

impl std::error::Error for MoveNodeError {}

impl StructuredError for MoveNodeError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::WrongDocument { .. } => ErrorCode::CommandRejected,
            Self::UnknownNode(_) => ErrorCode::UnknownNode,
            Self::UnknownActor(_) | Self::PermissionDenied { .. } => ErrorCode::PermissionDenied,
            Self::StaleVersion { .. } => ErrorCode::StaleData,
        }
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        match self {
            Self::WrongDocument { expected, actual } => {
                fields.insert("expected_document_id".into(), expected.to_string());
                fields.insert("actual_document_id".into(), actual.to_string());
            }
            Self::UnknownNode(node) => {
                fields.insert("node_id".into(), node.to_string());
            }
            Self::UnknownActor(actor) => {
                fields.insert("actor_id".into(), actor.to_string());
            }
            Self::PermissionDenied { actor, node } => {
                fields.insert("actor_id".into(), actor.to_string());
                fields.insert("node_id".into(), node.to_string());
            }
            Self::StaleVersion {
                node,
                expected,
                actual,
            } => {
                fields.insert("node_id".into(), node.to_string());
                fields.insert("expected_version".into(), expected.to_string());
                fields.insert("actual_version".into(), actual.to_string());
            }
        }
        fields
    }
}

impl From<MoveNodeError> for AppError {
    fn from(error: MoveNodeError) -> Self {
        AppError::from_structured(error)
    }
}

/// Plan a move that preserves the node's authored size.
///
/// The caller supplies the node version it read before confirming. A stale
/// version is rejected here and, independently, by the command's `ReadSet` at
/// commit time. A zero displacement returns [`MoveNodeOutcome::Unchanged`] so
/// no empty transaction or history entry is created.
pub fn plan_move_node(
    document: &Document,
    actor: ActorId,
    request: MoveNodeRequest,
) -> AppResult<MoveNodeOutcome> {
    if document.id != request.document_id {
        return Err(MoveNodeError::WrongDocument {
            expected: request.document_id,
            actual: document.id,
        }
        .into());
    }

    let node = document
        .nodes()
        .get(request.node_id)
        .ok_or(MoveNodeError::UnknownNode(request.node_id))?;

    let principal = document
        .principals()
        .get(&actor.get().as_u128())
        .ok_or(MoveNodeError::UnknownActor(actor))?;
    if !document.can(principal, Action::Write, request.node_id) {
        return Err(MoveNodeError::PermissionDenied {
            actor,
            node: request.node_id,
        }
        .into());
    }

    let actual = document.version_of(request.node_id);
    if actual != request.expected_version {
        return Err(MoveNodeError::StaleVersion {
            node: request.node_id,
            expected: request.expected_version,
            actual,
        }
        .into());
    }

    let from = node.transform;
    let to = Transform2D {
        position: request.target,
        ..from
    };
    if from.position == to.position {
        return Ok(MoveNodeOutcome::Unchanged {
            operation_id: request.operation_id,
            node_id: request.node_id,
        });
    }

    let read_set = ReadSet::Node {
        id: request.node_id,
        version: request.expected_version,
    };
    let command = ResolvedCommand::SetTransform {
        id: request.node_id,
        transform: to,
    };
    Ok(MoveNodeOutcome::Planned(Box::new(MoveNodePlan {
        operation_id: request.operation_id,
        document_id: request.document_id,
        node_id: request.node_id,
        expected_version: request.expected_version,
        from,
        to,
        read_set,
        command,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AttrValue, Attributes, Command, Decision, EventId, KindId, Policy, Principal,
        PrincipalKind, Revision, TransactionId,
    };

    const ACTOR_ID: u128 = 1;

    fn actor() -> ActorId {
        ActorId::from_u128(ACTOR_ID)
    }

    fn document_with_node() -> (Document, NodeId) {
        let mut document = Document::new(DocumentId::new());
        let actor = actor();
        let mut principal = Principal::new(actor, PrincipalKind::User);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow-edit".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write],
        });

        let id = NodeId::from_u128(7);
        let tx = TransactionId::from_u128(1);
        let command = Command::new(
            EventId::new(),
            tx,
            actor,
            Revision::new(1, actor),
            vec![],
            ResolvedCommand::AddNode {
                id,
                kind: KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::at(10.0, 20.0, 200.0, 120.0),
            },
        );
        document
            .commit(crate::Transaction::new(tx, actor, vec![command]))
            .unwrap();
        (document, id)
    }

    fn request(document: &Document, node: NodeId, target: Point2D) -> MoveNodeRequest {
        MoveNodeRequest {
            operation_id: OperationId::from_u128(9),
            document_id: document.id,
            node_id: node,
            expected_version: document.version_of(node),
            target,
        }
    }

    #[test]
    fn move_plan_preserves_size_and_carries_read_version() {
        let (document, node) = document_with_node();
        let request = request(&document, node, Point2D::from_f64(30.0, 20.0));
        let outcome = plan_move_node(&document, actor(), request).unwrap();

        let MoveNodeOutcome::Planned(plan) = outcome else {
            panic!("expected a planned move");
        };
        assert_eq!(plan.operation_id, OperationId::from_u128(9));
        assert_eq!(plan.from.size, plan.to.size);
        assert_eq!(plan.to.position, Point2D::from_f64(30.0, 20.0));
        assert_eq!(
            plan.read_set,
            ReadSet::Node {
                id: node,
                version: document.version_of(node),
            }
        );
        assert_eq!(
            plan.command,
            ResolvedCommand::SetTransform {
                id: node,
                transform: plan.to,
            }
        );
    }

    #[test]
    fn zero_displacement_returns_unchanged_without_command() {
        let (document, node) = document_with_node();
        let current = document.nodes().get(node).unwrap().transform;
        let request = request(&document, node, current.position);
        assert_eq!(
            plan_move_node(&document, actor(), request).unwrap(),
            MoveNodeOutcome::Unchanged {
                operation_id: OperationId::from_u128(9),
                node_id: node,
            }
        );
    }

    #[test]
    fn stale_version_is_rejected_with_stale_data() {
        let (document, node) = document_with_node();
        let mut request = request(&document, node, Point2D::from_f64(30.0, 20.0));
        request.expected_version = document.version_of(node) + 1;
        let error = plan_move_node(&document, actor(), request).unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleData);
        assert!(error.fields.contains_key("expected_version"));
        assert!(error.fields.contains_key("actual_version"));
    }

    #[test]
    fn unknown_node_is_rejected() {
        let (document, _) = document_with_node();
        let missing = NodeId::from_u128(99);
        let mut request = request(&document, missing, Point2D::from_f64(30.0, 20.0));
        request.expected_version = 0;
        let error = plan_move_node(&document, actor(), request).unwrap_err();
        assert_eq!(error.code, ErrorCode::UnknownNode);
    }

    #[test]
    fn denied_write_is_rejected_as_permission_denied() {
        let (mut document, node) = document_with_node();
        document.policies_mut().add(Policy {
            id: "deny-write".into(),
            effect: Decision::Deny,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Write],
        });
        let request = request(&document, node, Point2D::from_f64(30.0, 20.0));
        let error = plan_move_node(&document, actor(), request).unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
    }

    #[test]
    fn unknown_actor_is_rejected_as_permission_denied() {
        let (document, node) = document_with_node();
        let request = request(&document, node, Point2D::from_f64(30.0, 20.0));
        let error = plan_move_node(&document, ActorId::from_u128(99), request).unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
    }
}
