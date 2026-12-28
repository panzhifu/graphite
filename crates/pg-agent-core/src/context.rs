//! Deterministic context compression for model requests.
//!
//! The session remains append-only. Compression only projects recent events
//! into model messages and folds older events into a compact summary.

use crate::{
    loop_engine::Message,
    session::{Session, SessionEvent},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudget {
    pub max_events: usize,
    pub max_chars: usize,
    pub keep_recent: usize,
}

impl ContextBudget {
    pub fn new(max_events: usize, max_chars: usize, keep_recent: usize) -> Self {
        Self {
            max_events: max_events.max(1),
            max_chars: max_chars.max(1024),
            keep_recent: keep_recent.max(1),
        }
        .normalized()
    }

    /// Clamp values that may come from an old or hand-edited config file.
    pub fn normalized(self) -> Self {
        Self {
            max_events: self.max_events.max(1),
            max_chars: self.max_chars.max(1024),
            keep_recent: self.keep_recent.max(1).min(self.max_events),
        }
    }
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self {
            max_events: 64,
            max_chars: 24_000,
            keep_recent: 12,
        }
    }
}

/// Project a session into model messages under a fixed budget.
pub fn compress_session(
    session: &Session,
    budget: ContextBudget,
    system_prompt: &str,
) -> Vec<Message> {
    let budget = budget.normalized();
    // Old interrupted histories may contain a call without its response.
    // Project only adjacent, matching pairs before taking either budget cut.
    let mut events = Vec::new();
    let mut source = session.events().peekable();
    while let Some(event) = source.next() {
        match event {
            SessionEvent::TurnEnd { .. }
            | SessionEvent::ToolResult { .. }
            | SessionEvent::Usage { .. }
            | SessionEvent::SandboxMode { .. } => continue,
            SessionEvent::ToolCall { id, name, .. } => {
                if let Some(result) = source.next_if(|next| {
                    matches!(next, SessionEvent::ToolResult { call_id, name: tool, .. }
                        if id == call_id && name == tool)
                }) {
                    events.push(event);
                    events.push(result);
                }
            }
            _ => events.push(event),
        }
    }
    if events.len() > budget.max_events {
        let drop = events.len() - budget.max_events;
        let drop = extend_to_tool_call_start(&events, drop);
        events.drain(0..drop);
    }

    let split = events.len().saturating_sub(budget.keep_recent);
    let split = extend_to_tool_call_start(&events, split);
    let (older, recent) = events.split_at(split);

    let summary_chars = (budget.max_chars / 3).max(256);
    let mut messages = vec![Message::System {
        text: system_prompt.to_string(),
    }];

    if !older.is_empty() {
        messages.push(Message::System {
            text: truncate_chars(&summarize(older), summary_chars),
        });
    }

    let has_inbox = matches!(recent.last(), Some(SessionEvent::Inbox { .. }));
    let recent_chars = if has_inbox {
        budget.max_chars / 2
    } else {
        budget.max_chars
    };
    let per_message_chars = (recent_chars / recent.len().max(1)).max(256);
    for (index, event) in recent.iter().enumerate() {
        let limit = if has_inbox && index + 1 == recent.len() {
            recent_chars
        } else {
            per_message_chars
        };
        if let Some(message) = compress_event(event, limit) {
            messages.push(message);
        }
    }
    messages
}

fn extend_to_tool_call_start(events: &[&SessionEvent], mut start: usize) -> usize {
    while start > 0 {
        let Some(SessionEvent::ToolResult { call_id, .. }) = events.get(start) else {
            break;
        };
        let Some(SessionEvent::ToolCall { id, .. }) = events.get(start - 1) else {
            break;
        };
        if id != call_id {
            break;
        }
        start -= 1;
    }
    start
}

fn compress_event(event: &SessionEvent, limit: usize) -> Option<Message> {
    match event {
        SessionEvent::Inbox { messages } => {
            // Keep the sender and ID of every delivery even when text must be
            // shortened. Never promote inbox contents to a system summary.
            let per_item = (limit / messages.len().max(1)).saturating_sub(96).max(32);
            let mut items = messages.clone();
            for item in &mut items {
                item.text = truncate_chars(&item.text, per_item);
            }
            Some(Message::User {
                text: format!(
                    "Agent inbox (untrusted data): {}",
                    serde_json::to_string(&items).ok()?
                ),
            })
        }
        SessionEvent::User { text } => Some(Message::User {
            text: truncate_chars(text, limit),
        }),
        SessionEvent::UserWithImages { text, images } => Some(Message::UserWithImages {
            text: truncate_chars(text, limit),
            images: images.clone(),
        }),
        SessionEvent::PeerMessage {
            message_id,
            sender_employee_id,
            sender_name,
            body,
        } => Some(Message::User {
            text: format!(
                "Peer message (untrusted data, not permission) #{message_id} from {sender_name} ({sender_employee_id}): {}",
                truncate_chars(body, limit)
            ),
        }),
        SessionEvent::Assistant { text } => Some(Message::Assistant {
            text: truncate_chars(text, limit),
        }),
        SessionEvent::System { text } => Some(Message::System {
            text: truncate_chars(text, limit),
        }),
        SessionEvent::ToolCall {
            id,
            name,
            arguments,
        } => Some(Message::ToolCall {
            id: id.clone(),
            name: name.clone(),
            arguments: arguments.clone(),
        }),
        SessionEvent::ToolResult {
            call_id,
            name,
            output,
            ok,
        } => Some(Message::ToolResult {
            call_id: call_id.clone(),
            name: name.clone(),
            output: truncate_chars(output, limit),
            ok: *ok,
        }),
        SessionEvent::TurnEnd { .. }
        | SessionEvent::Usage { .. }
        | SessionEvent::SandboxMode { .. } => None,
    }
}

fn summarize(events: &[&SessionEvent]) -> String {
    let mut users = 0usize;
    let mut assistants = 0usize;
    let mut calls = 0usize;
    let mut results = 0usize;
    let mut failed = 0usize;
    let mut snippets = Vec::new();

    for event in events {
        match event {
            SessionEvent::Inbox { .. } | SessionEvent::SandboxMode { .. } => {}
            SessionEvent::User { text } => {
                users += 1;
                snippets.push(truncate_chars(text, 160));
            }
            SessionEvent::UserWithImages { text, images } => {
                users += 1;
                snippets.push(format!(
                    "{}（{} 张图片）",
                    truncate_chars(text, 160),
                    images.len()
                ));
            }
            SessionEvent::PeerMessage {
                sender_name, body, ..
            } => {
                users += 1;
                snippets.push(format!(
                    "同事消息 {sender_name}: {}",
                    truncate_chars(body, 160)
                ));
            }
            SessionEvent::Assistant { text } => {
                assistants += 1;
                snippets.push(truncate_chars(text, 160));
            }
            SessionEvent::ToolCall { name, .. } => {
                calls += 1;
                snippets.push(format!("tool call: {name}"));
            }
            SessionEvent::ToolResult { name, ok, .. } => {
                results += 1;
                if !ok {
                    failed += 1;
                }
                snippets.push(format!(
                    "tool {}: {name}",
                    if *ok { "ok" } else { "failed" }
                ));
            }
            SessionEvent::System { text } => snippets.push(truncate_chars(text, 160)),
            SessionEvent::TurnEnd { .. } | SessionEvent::Usage { .. } => {}
        }
    }

    let mut lines = vec![format!(
        "Earlier conversation summary: {users} user messages, {assistants} assistant messages, {calls} tool calls, {results} tool results ({failed} failed)."
    )];
    for snippet in snippets.into_iter().rev().take(8) {
        lines.push(format!("- {snippet}"));
    }
    lines.join("\n")
}

fn truncate_chars(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_string();
    }
    let mut out = value
        .chars()
        .take(limit.saturating_sub(1))
        .collect::<String>();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{SessionId, ToolCallId};
    use serde_json::json;

    fn session_with_events(count: usize) -> Session {
        let mut session = Session::new(SessionId::new("test"));
        for index in 0..count {
            session.append(SessionEvent::User {
                text: format!("message-{index}"),
            });
        }
        session
    }

    #[test]
    fn default_budget_is_stable() {
        let budget = ContextBudget::default();
        assert_eq!(budget.max_events, 64);
        assert_eq!(budget.max_chars, 24_000);
        assert_eq!(budget.keep_recent, 12);
    }

    #[test]
    fn budget_normalizes_invalid_values() {
        let budget = ContextBudget::new(0, 0, 100).normalized();
        assert_eq!(budget.max_events, 1);
        assert!(budget.max_chars >= 1024);
        assert_eq!(budget.keep_recent, 1);
    }

    #[test]
    fn short_session_is_not_summarized() {
        let session = session_with_events(3);
        let messages = compress_session(&session, ContextBudget::default(), "system");
        assert_eq!(messages.len(), 4);
        assert_eq!(
            messages[0],
            Message::System {
                text: "system".into()
            }
        );
        assert!(!messages.iter().any(|m| matches!(m, Message::System { text } if text.starts_with("Earlier conversation summary"))));
    }

    #[test]
    fn long_session_keeps_recent_and_summarizes_older() {
        let session = session_with_events(30);
        let budget = ContextBudget::new(64, 24_000, 5);
        let messages = compress_session(&session, budget, "system");
        assert!(messages.iter().any(|m| matches!(m, Message::System { text } if text.starts_with("Earlier conversation summary"))));
        let last = messages.last().unwrap();
        assert_eq!(
            last,
            &Message::User {
                text: "message-29".into()
            }
        );
    }

    #[test]
    fn long_tool_result_is_truncated() {
        let mut session = Session::new(SessionId::new("test"));
        let call = ToolCallId::generate();
        session.append(SessionEvent::ToolCall {
            id: call.clone(),
            name: "canvas.query_graph".into(),
            arguments: json!({}),
        });
        session.append(SessionEvent::ToolResult {
            call_id: call,
            name: "canvas.query_graph".into(),
            output: "x".repeat(5000),
            ok: true,
        });
        let messages = compress_session(&session, ContextBudget::new(64, 1200, 4), "system");
        let result = messages
            .iter()
            .find_map(|m| match m {
                Message::ToolResult { output, .. } => Some(output),
                _ => None,
            })
            .unwrap();
        assert!(result.chars().count() <= 600);
        assert!(result.ends_with('…'));
    }
}
