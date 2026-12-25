use crate::ToolContext;
use pg_agent_core::{AgentError, AgentResult};
use pg_model::{Action, Document, KindId, NodeId, ResolvedCommand, Revision};

/// The application selects the projection and encoding by kind and content version.
pub trait CanvasText: Send + Sync {
    fn read(&self, doc: &Document, id: NodeId, kind: KindId) -> Option<String>;
    /// Missing node means creation. Return Ok(None) only for an unchanged value.
    fn plan(
        &self,
        doc: &Document,
        id: NodeId,
        kind: KindId,
        text: &str,
        base: Revision,
    ) -> AgentResult<Option<ResolvedCommand>>;
}

impl ToolContext<'_> {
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

#[cfg(test)]
pub(crate) struct TestText;
#[cfg(test)]
impl CanvasText for TestText {
    fn read(&self, doc: &Document, id: NodeId, _: KindId) -> Option<String> {
        Some(doc.text_of(id))
    }
    fn plan(
        &self,
        doc: &Document,
        node: NodeId,
        _: KindId,
        text: &str,
        base: Revision,
    ) -> AgentResult<Option<ResolvedCommand>> {
        let mut buffer = doc.text_buffer(node).cloned().unwrap_or_default();
        let chars = buffer.live_chars();
        let mut ops: Vec<_> = chars
            .iter()
            .map(|(id, _)| pg_model::TextOp::Delete { target: *id })
            .collect();
        ops.extend(buffer.insert_ops(text, chars.last().map(|(id, _)| *id), base));
        Ok((!ops.is_empty()).then_some(ResolvedCommand::EditText { node, ops }))
    }
}
