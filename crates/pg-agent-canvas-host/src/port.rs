//! The narrow port through which agent tools reach the document kernel.

use std::fmt;

#[cfg(test)]
use pg_model::{Action, Attributes, Decision, Policy, Principal, PrincipalKind};
use pg_model::{ActorId, CommandEngine, Document, EngineError, Revision, Transaction};

/// Why a tool submission failed at the port boundary.
#[derive(Clone, PartialEq, Eq)]
pub enum PortError {
    /// Plugin validation or ABAC / optimistic-lock rejection.
    Rejected(EngineError),
    /// The port is disconnected (e.g. UI pump stopped).
    Closed,
}

impl fmt::Display for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(_) => f.write_str("command rejected"),
            Self::Closed => write!(f, "canvas port closed"),
        }
    }
}

impl fmt::Debug for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl std::error::Error for PortError {}

impl pg_error::StructuredError for PortError {
    fn code(&self) -> pg_error::ErrorCode {
        match self {
            Self::Rejected(error) => pg_error::StructuredError::code(error),
            Self::Closed => pg_error::ErrorCode::CommandRejected,
        }
    }

    fn fields(&self) -> std::collections::BTreeMap<String, String> {
        let mut fields = std::collections::BTreeMap::new();
        match self {
            Self::Rejected(_) => {}
            Self::Closed => {
                fields.insert("reason".into(), "canvas port closed".into());
            }
        }
        fields
    }
}

impl From<PortError> for pg_error::AppError {
    fn from(error: PortError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

impl From<PortError> for pg_agent_core::AgentError {
    fn from(error: PortError) -> Self {
        pg_agent_core::AgentError::ToolFailed {
            name: "canvas".into(),
            message: error.to_string(),
        }
    }
}

/// Read/write channel between an agent and the document kernel.
///
/// Implementors must funnel writes through the host's single write path so
/// agent edits share plugin validation, ABAC, the event log and history with
/// user edits. A test embeds [`CommandEngine`] directly; a GUI host forwards
/// transactions to its UI thread.
pub trait CanvasPort: Send {
    fn text_attribute(&self, _kind: pg_model::KindId) -> Option<&'static str> {
        None
    }

    fn submit(&mut self, transaction: Transaction) -> Result<(), PortError>;

    /// Queued hosts must carry the guard to the actual transaction boundary.
    fn submit_move(
        &mut self,
        tx: Transaction,
        guard: crate::MoveGuard,
    ) -> Result<crate::Receipt, crate::MoveFailure> {
        guard.check(self.document())?;
        self.submit(tx)?;
        Ok(crate::Receipt {
            version: self.document().version_of(guard.request().node_id),
            change_id: self.document().change_count(),
        })
    }
    fn document(&self) -> &Document;

    /// Optional downcast for test/host inspection only.
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }

    /// Optional downcast for test/host extraction.
    fn into_any(self: Box<Self>) -> Option<Box<dyn std::any::Any>> {
        None
    }

    /// Allocate the next revision for `actor` from the document's lamport clock.
    /// CanvasContext uses this to seed unique CRDT character ids.
    fn next_revision(&mut self, actor: ActorId) -> Revision;

    /// Replay the most recent transaction's inverse through the host's history
    /// stack. The GUI host routes this to its `DocumentHistory`; an embedded
    /// [`CommandEngine`] falls back to `Document::undo_last`.
    fn undo_last(&mut self) -> Result<(), PortError>;
}

impl CanvasPort for CommandEngine {
    fn submit(&mut self, transaction: Transaction) -> Result<(), PortError> {
        self.submit(transaction).map_err(PortError::Rejected)
    }

    fn document(&self) -> &Document {
        self.document()
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn into_any(self: Box<Self>) -> Option<Box<dyn std::any::Any>> {
        Some(self)
    }

    fn next_revision(&mut self, actor: ActorId) -> Revision {
        self.revision_for(actor)
    }

    fn undo_last(&mut self) -> Result<(), PortError> {
        self.undo_last()
            .map(|_| ())
            .map_err(|error| PortError::Rejected(EngineError::Document(error)))
    }
}

/// Register an agent principal with an allow policy in `document`.
///
/// ABAC still evaluates every transaction, so tightening or removing the
/// policy is enough to revoke agent writes without touching tool code.
#[cfg(test)]
pub fn register_agent_principal(document: &mut Document, actor: ActorId) {
    document.register_principal(Principal::new(actor, PrincipalKind::Agent));
    document.policies_mut().add(Policy {
        id: format!("agent-{actor}"),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![
            Action::Read,
            Action::Write,
            Action::Create,
            Action::Delete,
            Action::Traverse,
        ],
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::DocumentId;

    #[test]
    fn next_revision_advances_lamport() {
        let mut engine = CommandEngine::new(Document::new(DocumentId::new()));
        let actor = ActorId::from_u128(1);
        let a = engine.next_revision(actor);
        let b = engine.next_revision(actor);
        assert!(b.lamport() > a.lamport());
        assert_eq!(a.peer(), actor);
    }
}
