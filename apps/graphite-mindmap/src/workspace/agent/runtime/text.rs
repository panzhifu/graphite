use super::{PortError, rejected};
use pg_agent_canvas_host::CanvasText;
use pg_agent_core::{AgentError, AgentResult};
use pg_model::{
    AttributeTarget, Document, KindId, NodeFlags, NodeId, ResolvedCommand as Cmd, Revision,
    Transaction,
};

pub(super) struct EditorText;

impl CanvasText for EditorText {
    fn read(&self, doc: &Document, id: NodeId, kind: KindId) -> Option<String> {
        let node = doc.nodes().get(id).filter(|n| n.kind == kind)?;
        if graphite_notes::is_note(kind) {
            return graphite_notes::title(node);
        }
        crate::node_registry::NodeKindRegistry::entry(kind).map(|_| doc.text_of(id))
    }

    fn plan(
        &self,
        doc: &Document,
        id: NodeId,
        kind: KindId,
        text: &str,
        base: Revision,
    ) -> AgentResult<Option<Cmd>> {
        let denied = || AgentError::InvalidArguments("节点文本不可编辑".into());
        let current = doc.nodes().get(id);
        if current.is_some_and(|n| n.kind != kind || n.flags.contains(NodeFlags::LOCKED)) {
            return Err(denied());
        }
        if !graphite_notes::is_note(kind) {
            crate::node_registry::NodeKindRegistry::entry(kind).ok_or_else(denied)?;
            return Ok(crate::app_state::replacement_text(doc, id, text, base));
        }
        let Some(node) = current else {
            return graphite_notes::initial_command(id, kind, text)
                .map(Some)
                .ok_or_else(denied);
        };
        if graphite_notes::title(node).ok_or_else(denied)? == text {
            return Ok(None);
        }
        graphite_notes::edit_field(doc, id, graphite_notes::NOTE_TITLE, text)
            .map(Some)
            .ok_or_else(denied)
    }
}

pub(super) fn prepare(doc: &Document, tx: &mut Transaction) -> Result<(), PortError> {
    if let [add] = tx.commands.as_slice()
        && let Cmd::AddNode { id, kind, .. } = add.payload
        && graphite_notes::is_note(kind)
    {
        let initial = graphite_notes::initial_command(id, kind, "")
            .ok_or_else(|| rejected("笔记初始化失败"))?;
        let next = add
            .revision
            .lamport()
            .checked_add(1)
            .ok_or_else(|| rejected("修订号超出范围"))?;
        tx.commands.push(pg_model::Command::new(
            pg_model::EventId::new(),
            tx.id,
            tx.actor,
            Revision::new(next, tx.actor),
            vec![],
            initial,
        ));
    }
    for command in &tx.commands {
        if let Cmd::SetAttribute {
            target: AttributeTarget::Node(id),
            key,
            ..
        } = &command.payload
            && doc
                .nodes()
                .get(*id)
                .is_some_and(|n| graphite_notes::is_note(n.kind))
            && (key.starts_with("note.")
                || key.starts_with("composite.")
                || matches!(key.as_str(), "blocks" | "graphite.composite.blocks"))
        {
            return Err(rejected("笔记字段须通过内容命令编辑"));
        }
    }
    Ok(())
}

pub(super) fn targets_placeholder(state: &crate::app_state::AppState, payload: &Cmd) -> bool {
    let existing = |id| state.engine.nodes().contains(id) && state.read_only(id);
    match payload {
        Cmd::SetAttribute {
            target: AttributeTarget::Node(id),
            ..
        }
        | Cmd::SetNodeContent { id, .. }
        | Cmd::SetTransform { id, .. }
        | Cmd::ResizeNode { id, .. }
        | Cmd::EditText { node: id, .. }
        | Cmd::Custom {
            target: Some(id), ..
        } => existing(*id),
        Cmd::RemoveNode { id } => state.protects_placeholder(*id),
        Cmd::AddEdge { source, target, .. } => existing(*source) || existing(*target),
        Cmd::ConnectPorts { connection, .. } => {
            existing(connection.source.node) || existing(connection.target.node)
        }
        _ => false,
    }
}
