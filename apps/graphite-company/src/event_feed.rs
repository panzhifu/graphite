//! Read-only summaries of document events for the status-bar feed.

use pg_model::ResolvedCommand as Command;

pub(crate) const EVENT_FEED_LIMIT: usize = 5;

/// One event summary shown in the read-only status-bar feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EventFeedLine {
    pub(crate) revision: u64,
    pub(crate) summary: String,
}

impl EventFeedLine {
    pub(crate) fn new(event: &pg_model::Event) -> Self {
        Self {
            revision: event.revision.lamport(),
            summary: event_summary(event),
        }
    }
}

/// Format feed lines for display, newest first. Storage is oldest first, so
/// `lines[0]` in the result is the latest event.
pub(crate) fn format_event_feed_lines(lines: &[EventFeedLine]) -> Vec<String> {
    lines
        .iter()
        .rev()
        .take(EVENT_FEED_LIMIT)
        .map(|line| format!("事件 · r{} · {}", line.revision, line.summary))
        .collect()
}

fn event_summary(event: &pg_model::Event) -> String {
    let id = |node: pg_model::NodeId| {
        let text = node.to_string();
        crate::app_state::short_document_id(&text).to_owned()
    };
    match &event.payload {
        Command::AddNode { kind, .. } => format!(
            "添加节点 {}",
            crate::app_state::short_document_id(&kind.to_string())
        ),
        Command::RemoveNode { id: node } => format!("删除节点 {}", id(*node)),
        Command::SetTransform { .. } => "移动节点".into(),
        Command::SetNodeFlag { enabled, .. } => flag_summary(*enabled),
        Command::SetAttribute { key, .. } => format!("设置属性 {key}"),
        Command::SetParent { .. } => "调整父子关系".into(),
        Command::AddEdge { .. } => "添加连线".into(),
        Command::RemoveEdge { .. } => "删除连线".into(),
        Command::SetComponent { .. } => "设置组件".into(),
        Command::SetNodeContent { .. } => "编辑节点内容".into(),
        Command::SetNodeTags { .. } => "编辑节点标签".into(),
        Command::EditText { .. } => "编辑文本".into(),
        Command::RenameNode { name, .. } => format!("重命名 {}", truncate_summary(name)),
        Command::SetNodeFlags { enabled, .. } => flag_summary(*enabled),
        Command::RemoveAttribute { key, .. } => format!("删除属性 {key}"),
        Command::RemoveComponent { .. } => "删除组件".into(),
        Command::ReorderChild { .. } => "调整子节点顺序".into(),
        Command::Custom { operation, .. } => format!("插件操作 {}", truncate_summary(operation)),
        Command::ConnectPorts { .. } => "连接端口".into(),
        Command::ReconnectPorts { .. } => "重连端口".into(),
        Command::ResizeNode { .. } => "调整节点尺寸".into(),
        Command::UndoTransaction { .. } => "撤销".into(),
        Command::RedoTransaction { .. } => "重做".into(),
    }
}

fn flag_summary(enabled: bool) -> String {
    if enabled {
        "设置节点标记"
    } else {
        "清除节点标记"
    }
    .into()
}

fn truncate_summary(text: &str) -> String {
    const MAX_CHARS: usize = 12;
    let mut summary: String = text.chars().take(MAX_CHARS).collect();
    if text.chars().count() > MAX_CHARS {
        summary.push('…');
    }
    summary
}

#[cfg(test)]
#[path = "event_feed_tests.rs"]
mod tests;
