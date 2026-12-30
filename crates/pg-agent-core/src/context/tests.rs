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
    assert_eq!(budget.max_events, 200);
    assert_eq!(budget.max_chars, 100_000);
    assert_eq!(budget.keep_recent, 30);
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
    assert!(!messages.iter().any(|m| matches!(m, Message::System { text } if text.starts_with("Earlier conversation checkpoint"))));
}

#[test]
fn session_within_budget_is_not_summarized() {
    let session = session_with_events(30);
    let budget = ContextBudget::new(64, 24_000, 5);
    let messages = compress_session(&session, budget, "system");
    assert!(!messages.iter().any(|m| matches!(m, Message::System { text } if text.starts_with("Earlier conversation checkpoint"))));
    assert_eq!(messages.len(), 31);
    let last = messages.last().unwrap();
    assert_eq!(
        last,
        &Message::User {
            text: "message-29".into()
        }
    );
}

#[test]
fn long_session_keeps_recent_and_summarizes_older() {
    let session = session_with_events(30);
    let budget = ContextBudget::new(10, 1024, 5);
    let messages = compress_session(&session, budget, "system");
    assert!(messages.iter().any(|m| matches!(m, Message::System { text } if text.starts_with("Earlier conversation checkpoint"))));
    let last = messages.last().unwrap();
    assert_eq!(
        last,
        &Message::User {
            text: "message-29".into()
        }
    );
}

#[test]
fn checkpoint_preserves_requests_actions_and_failures() {
    let mut session = Session::new(SessionId::new("structured"));
    session.append(SessionEvent::User {
        text: "修复登录接口".into(),
    });
    let call = ToolCallId::generate();
    session.append(SessionEvent::ToolCall {
        id: call.clone(),
        name: "developer.file.read".into(),
        arguments: json!({"path": "src/login.rs"}),
    });
    session.append(SessionEvent::ToolResult {
        call_id: call,
        name: "developer.file.read".into(),
        output: "permission denied".into(),
        ok: false,
    });
    session.append(SessionEvent::Assistant {
        text: "需要先确认权限".into(),
    });
    for index in 0..8 {
        session.append(SessionEvent::User {
            text: format!("follow-up-{index}"),
        });
    }
    let messages = compress_session(&session, ContextBudget::new(5, 24_000, 3), "system");
    let summary = messages
        .iter()
        .find_map(|message| match message {
            Message::System { text } if text.starts_with("Earlier conversation checkpoint") => {
                Some(text)
            }
            _ => None,
        })
        .unwrap();
    assert!(summary.contains("修复登录接口"));
    assert!(summary.contains("src/login.rs"));
    assert!(summary.contains("permission denied"));
}

#[test]
fn long_tool_result_is_pruned_or_bounded() {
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
        output: "x".repeat(9000),
        ok: true,
    });
    let messages = compress_session(&session, ContextBudget::default(), "system");
    let result = messages
        .iter()
        .find_map(|m| match m {
            Message::ToolResult { output, .. } => Some(output),
            _ => None,
        })
        .unwrap();
    assert!(result.contains("tool result middle pruned"));
    assert!(result.starts_with(&"x".repeat(100)));
    assert!(result.ends_with(&"x".repeat(100)));
    assert!(result.chars().count() < 6000);
}

#[test]
fn tight_character_budget_still_bounds_single_tool_result() {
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
    assert!(result.chars().count() <= 1100);
    assert!(result.ends_with('…'));
}
