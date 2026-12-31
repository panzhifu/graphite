use super::*;
use crate::context_policy::{ContextPolicy, resolve_context_spec};
use crate::session::{SessionId, ToolCallId};

#[test]
fn compaction_projection_restores_file_read_ledger() {
    let mut session = Session::new(SessionId::new("ledger-projection"));
    let call = ToolCallId::generate();
    session.append(SessionEvent::ToolCall {
        id: call.clone(),
        name: "developer.file.read".into(),
        arguments: serde_json::json!({"path": "src/lib.rs"}),
    });
    session.append(SessionEvent::ToolResult {
        call_id: call,
        name: "developer.file.read".into(),
        output: serde_json::json!({
            "path": "src/lib.rs",
            "workspace": "/repo",
            "file_hash": "abcdef0123456789",
            "start_line": 1,
            "end_line": 120,
            "total_lines": 500,
            "content": "1\tfn main() {}"
        })
        .to_string(),
        ok: true,
    });
    session.append(SessionEvent::Compaction {
        summary: "checkpoint summary".into(),
        first_kept_seq: 2,
        tokens_before: 500,
    });
    session.append(SessionEvent::User {
        text: "continue".into(),
    });
    let spec = resolve_context_spec(ContextPolicy::default(), 1_000_000, Some(32_768));
    let messages = compress_session_with_spec(&session, &spec, "system");
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::System { text }
            if text.contains("File read ledger")
                && text.contains("repo/src/lib.rs")
                && text.contains("hash abcdef01")
                && text.contains("lines 1-120 of 500")
    )));
}

#[test]
fn serialize_prunes_long_tool_results() {
    let call = ToolCallId::generate();
    let result = SessionEvent::ToolResult {
        call_id: call,
        name: "developer.file.read".into(),
        output: format!("{}{}", "a".repeat(5000), "z".repeat(5000)),
        ok: true,
    };
    let text = serialize_for_summary(&[&result]);
    assert!(text.contains("[Tool result"));
    assert!(text.contains("[... tool result middle pruned ...]"));
    assert!(text.chars().count() < 6000);
}

#[test]
fn spec_projection_uses_checkpoint_and_retained_tail() {
    let mut session = Session::new(SessionId::new("checkpoint"));
    session.append(SessionEvent::User { text: "old".into() });
    session.append(SessionEvent::Compaction {
        summary: "checkpoint summary".into(),
        first_kept_seq: 1,
        tokens_before: 500,
    });
    session.append(SessionEvent::User {
        text: "recent".into(),
    });
    let spec = resolve_context_spec(ContextPolicy::default(), 1_000_000, Some(32_768));
    let messages = compress_session_with_spec(&session, &spec, "system");
    assert!(matches!(
        &messages[0],
        Message::System { text } if text == "system"
    ));
    assert!(matches!(
        &messages[1],
        Message::User { text }
            if text.contains("automatically generated checkpoint")
                && text.contains("<compacted-summary>\ncheckpoint summary\n</compacted-summary>")
    ));
    assert!(!messages.iter().any(|message| matches!(
        message,
        Message::User { text } if text == "old"
    )));
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::User { text } if text == "recent"
    )));
}

#[test]
fn spec_projection_keeps_full_history_below_threshold() {
    let mut session = Session::new(SessionId::new("full-history"));
    for index in 0..30 {
        session.append(SessionEvent::User {
            text: format!("{}-{index}", "事实".repeat(500)),
        });
    }
    let spec = resolve_context_spec(ContextPolicy::default(), 1_000_000, Some(32_768));
    let messages = compress_session_with_spec(&session, &spec, "system");
    assert_eq!(messages.len(), 31);
    assert!(!messages.iter().any(|message| matches!(
        message,
        Message::System { text } if text.starts_with("Earlier conversation checkpoint")
    )));
    let user_texts: Vec<_> = messages
        .iter()
        .filter_map(|message| match message {
            Message::User { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(user_texts.len(), 30);
    assert_eq!(user_texts[0], format!("{}-0", "事实".repeat(500)));
    assert_eq!(user_texts[29], format!("{}-29", "事实".repeat(500)));
}

#[test]
fn spec_projection_after_checkpoint_keeps_events_verbatim() {
    let mut session = Session::new(SessionId::new("checkpoint-tail"));
    session.append(SessionEvent::User {
        text: "before-checkpoint".into(),
    });
    session.append(SessionEvent::Compaction {
        summary: "checkpoint summary".into(),
        first_kept_seq: 2,
        tokens_before: 500,
    });
    for index in 0..20 {
        session.append(SessionEvent::User {
            text: format!("{}-{index}", "尾部".repeat(500)),
        });
    }
    let spec = resolve_context_spec(ContextPolicy::default(), 1_000_000, Some(32_768));
    let messages = compress_session_with_spec(&session, &spec, "system");
    assert_eq!(messages.len(), 22);
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::User { text } if text.contains("<compacted-summary>\ncheckpoint summary\n</compacted-summary>")
    )));
    assert!(!messages.iter().any(|message| matches!(
        message,
        Message::System { text } if text.starts_with("Earlier conversation checkpoint")
    )));
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::User { text } if text == &format!("{}-0", "尾部".repeat(500))
    )));
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::User { text } if text == &format!("{}-19", "尾部".repeat(500))
    )));
}
