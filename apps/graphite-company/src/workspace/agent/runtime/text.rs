use super::{PortError, rejected};
use graphite_company_model::{CompanyContent, DISPLAY_CARD, TEXT_CARD};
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
        if matches!(kind, DISPLAY_CARD | TEXT_CARD) {
            return CompanyContent::read(node)
                .ok()
                .map(|v| v.title().to_owned());
        }
        crate::node_registry::NodeKindRegistry::entry(kind)
            .filter(|e| !e.is_template())
            .map(|_| doc.text_of(id))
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
        if kind == DISPLAY_CARD {
            return Err(denied());
        }
        if kind == TEXT_CARD {
            if self.read(doc, id, kind).ok_or_else(denied)? == text {
                return Ok(None);
            }
            return crate::node_ui::company_title(doc, id, text)
                .map(Some)
                .ok_or_else(denied);
        }
        if !graphite_notes::is_note(kind) {
            crate::node_registry::NodeKindRegistry::entry(kind)
                .filter(|e| !e.is_template())
                .ok_or_else(denied)?;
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
        if let Cmd::AddNode { kind, .. } = command.payload
            && (matches!(kind, DISPLAY_CARD | TEXT_CARD)
                || crate::node_registry::NodeKindRegistry::entry(kind)
                    .is_some_and(|e| e.is_template()))
        {
            return Err(rejected("公司卡片需要有效内容"));
        }
        if let Cmd::SetAttribute {
            target: AttributeTarget::Node(id),
            key,
            ..
        } = &command.payload
            && let Some(node) = doc.nodes().get(*id)
        {
            if matches!(node.kind, DISPLAY_CARD | TEXT_CARD)
                && (CompanyContent::read(node).is_err()
                    || [
                        "task.",
                        "document.",
                        "employee.",
                        "graphite.",
                        "organization.",
                    ]
                    .iter()
                    .any(|p| key.starts_with(p)))
            {
                return Err(rejected("公司字段须通过内容命令编辑"));
            }
            if graphite_notes::is_note(node.kind) && !graphite_notes::editable(node) {
                return Err(rejected("不支持的笔记版本"));
            }
        }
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
