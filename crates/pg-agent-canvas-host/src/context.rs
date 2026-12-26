//! Per-call canvas context passed to tools registered in the unified runtime.

use crate::{CanvasPort, CanvasText};
use pg_agent_core::{AgentError, AgentResult};
use pg_model::{
    Action, ActorId, Document, DocumentId, KindId, NodeId, ReadSet, ResolvedCommand, Revision,
    TransactionId,
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallSource {
    Drag,
    Shortcut,
    Agent,
    Workflow,
    Child,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller {
    pub actor: ActorId,
    pub document_id: DocumentId,
    pub source: CallSource,
}

/// Host context for the unified canvas tool registry. Owns the port for the
/// lifetime of the registry/host and carries per-call identity plus text access.
pub struct CanvasContext {
    port: Box<dyn CanvasPort>,
    actor: ActorId,
    caller: Caller,
    seq: Option<u64>,
    pub(crate) text: Option<Arc<dyn CanvasText>>,
}

impl CanvasContext {
    pub fn new(port: impl CanvasPort + 'static, actor: ActorId, source: CallSource) -> Self {
        let document_id = port.document().id;
        Self {
            port: Box::new(port),
            actor,
            caller: Caller {
                actor,
                document_id,
                source,
            },
            seq: None,
            text: None,
        }
    }

    pub fn from_boxed(port: Box<dyn CanvasPort>, actor: ActorId, source: CallSource) -> Self {
        let document_id = port.document().id;
        Self {
            port,
            actor,
            caller: Caller {
                actor,
                document_id,
                source,
            },
            seq: None,
            text: None,
        }
    }

    pub(crate) fn reset_for_call(&mut self, caller: Caller, text: Option<Arc<dyn CanvasText>>) {
        self.caller = caller;
        self.actor = caller.actor;
        self.seq = None;
        self.text = text;
    }

    pub fn caller(&self) -> Caller {
        self.caller
    }

    pub fn actor(&self) -> ActorId {
        self.actor
    }

    pub fn text_attribute(&self, kind: KindId) -> Option<&'static str> {
        self.port.text_attribute(kind)
    }

    pub fn document(&self) -> &Document {
        self.port.document()
    }

    pub fn port_mut(&mut self) -> &mut dyn CanvasPort {
        &mut *self.port
    }

    pub fn port_as<P: 'static>(&mut self) -> Option<&mut P> {
        self.port.as_any_mut()?.downcast_mut()
    }

    pub fn into_port<P: 'static>(self) -> Option<P> {
        let any = self.port.into_any()?;
        any.downcast::<P>().ok().map(|boxed| *boxed)
    }

    pub fn next_revision(&mut self) -> Revision {
        let revision = self.seq.map_or_else(
            || self.port.next_revision(self.actor),
            |seq| Revision::new(seq, self.actor),
        );
        self.seq = Some(revision.lamport().saturating_add(1));
        revision
    }

    pub fn reserve(&mut self, count: u64) -> Revision {
        let revision = self.next_revision();
        self.seq = Some(revision.lamport().saturating_add(count.max(1)));
        revision
    }

    pub fn node_read(&self, id: NodeId) -> ReadSet {
        ReadSet::Node {
            id,
            version: self.document().version_of(id),
        }
    }

    pub fn undo_last(&mut self) -> Result<(), crate::PortError> {
        self.port.undo_last()
    }

    fn command_in(
        &mut self,
        transaction: TransactionId,
        payload: ResolvedCommand,
        reads: Vec<ReadSet>,
    ) -> pg_model::Command {
        pg_model::Command::new(
            pg_model::EventId::new(),
            transaction,
            self.actor,
            self.next_revision(),
            reads,
            payload,
        )
    }

    pub fn submit_all(
        &mut self,
        drafts: Vec<(ResolvedCommand, Vec<ReadSet>)>,
    ) -> Result<(), crate::PortError> {
        if drafts.is_empty() {
            return Ok(());
        }
        let transaction = TransactionId::new();
        let commands = drafts
            .into_iter()
            .map(|(payload, reads)| self.command_in(transaction, payload, reads))
            .collect();
        self.port.submit(pg_model::Transaction::new(
            transaction,
            self.actor,
            commands,
        ))
    }

    pub fn submit_payload(
        &mut self,
        payload: ResolvedCommand,
        reads: Vec<ReadSet>,
    ) -> Result<(), crate::PortError> {
        self.submit_all(vec![(payload, reads)])
    }

    pub fn read_text(&self, id: NodeId, kind: KindId) -> Option<String> {
        self.text
            .as_ref()
            .and_then(|adapter| adapter.read(self.document(), id, kind))
    }

    pub(crate) fn plan_text(
        &mut self,
        id: NodeId,
        kind: KindId,
        text: &str,
    ) -> AgentResult<Option<ResolvedCommand>> {
        let denied = || AgentError::InvalidArguments("text unavailable".into());
        let doc = self.document();
        let principal = doc
            .principals()
            .get(&self.actor().get().as_u128())
            .ok_or_else(denied)?;
        if doc.nodes().contains(id)
            && !(doc.can(principal, Action::Read, id) && doc.can(principal, Action::Write, id))
        {
            return Err(denied());
        }
        let adapter = self.text.clone().ok_or_else(denied)?;
        let base = self.reserve(text.chars().count() as u64);
        adapter.plan(self.document(), id, kind, text, base)
    }
}
