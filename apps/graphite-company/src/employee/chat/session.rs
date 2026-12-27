//! Persistent per-employee chat sessions stored as JSONL under
//! `agent-company/employee-sessions/<employee_id>/`.

use super::approval::{ChatMessage, Role};
use super::images;
use pg_agent_core::{Session, SessionEvent, SessionStore};
use std::path::{Path, PathBuf};

pub(super) fn load_latest(employee_id: &str) -> Result<Option<Session>, String> {
    load_latest_at(&default_root(), employee_id)
}

pub(super) fn save(employee_id: &str, session: &Session) -> Result<(), String> {
    save_at(&default_root(), employee_id, session)
}

fn default_root() -> PathBuf {
    pg_config::FileConfigStore::default_directory()
}

fn session_dir(root: &Path, employee_id: &str) -> Result<PathBuf, String> {
    let safe = !employee_id.is_empty()
        && employee_id.len() <= 64
        && employee_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !safe {
        return Err(format!(
            "invalid employee id for session storage: {employee_id}"
        ));
    }
    Ok(root
        .join("agent-company")
        .join("employee-sessions")
        .join(employee_id))
}

pub(super) fn load_latest_at(root: &Path, employee_id: &str) -> Result<Option<Session>, String> {
    let dir = session_dir(root, employee_id)?;
    let store = SessionStore::new(dir);
    let ids = store.recent_ids().map_err(|error| error.to_string())?;
    let Some(id) = ids.first() else {
        return Ok(None);
    };
    let session = store.read(id).map_err(|error| error.to_string())?;
    Ok(Some(session))
}

pub(super) fn save_at(root: &Path, employee_id: &str, session: &Session) -> Result<(), String> {
    let dir = session_dir(root, employee_id)?;
    let store = SessionStore::new(dir);
    store.persist(session).map_err(|error| error.to_string())
}

/// Rebuild the visible chat bubbles from stored session events. Tool calls
/// and results remain part of the model context but stay hidden in the UI.
pub(super) fn messages(session: &Session) -> Vec<ChatMessage> {
    let mut messages: Vec<ChatMessage> = Vec::new();
    for event in session.events() {
        match event {
            SessionEvent::User { text } => messages.push(ChatMessage {
                role: Role::User,
                text: text.clone(),
                reasoning: String::new(),
                images: Vec::new(),
                peer_from: None,
            }),
            SessionEvent::UserWithImages {
                text,
                images: models,
            } => messages.push(ChatMessage {
                role: Role::User,
                text: text.clone(),
                reasoning: String::new(),
                images: models
                    .iter()
                    .filter_map(|model| images::from_model(model).ok())
                    .collect(),
                peer_from: None,
            }),
            SessionEvent::Assistant { text } => {
                if text.trim().is_empty() {
                    continue;
                }
                if let Some(last) = messages.last_mut()
                    && last.role == Role::Assistant
                {
                    if !last.text.is_empty() {
                        last.text.push('\n');
                    }
                    last.text.push_str(text);
                } else {
                    messages.push(ChatMessage {
                        role: Role::Assistant,
                        text: text.clone(),
                        reasoning: String::new(),
                        images: Vec::new(),
                        peer_from: None,
                    });
                }
            }
            SessionEvent::PeerMessage {
                sender_name, body, ..
            } => messages.push(ChatMessage {
                role: Role::Peer,
                text: body.clone(),
                reasoning: String::new(),
                images: Vec::new(),
                peer_from: Some(sender_name.clone()),
            }),
            _ => {}
        }
    }
    messages
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_core::SessionId;

    #[test]
    fn saves_and_loads_latest_session_per_employee() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = Session::new(SessionId::new("first"));
        first.append(SessionEvent::User {
            text: "older".into(),
        });
        save_at(dir.path(), "GH-0001", &first).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut second = Session::new(SessionId::new("second"));
        second.append(SessionEvent::User {
            text: "newer".into(),
        });
        save_at(dir.path(), "GH-0001", &second).unwrap();
        let loaded = load_latest_at(dir.path(), "GH-0001").unwrap().unwrap();
        assert_eq!(loaded.id().as_str(), "second");
        assert!(load_latest_at(dir.path(), "GH-0002").unwrap().is_none());
        assert!(session_dir(dir.path(), "../escape").is_err());
    }

    #[test]
    fn rebuilds_user_messages_with_image_events() {
        let mut session = Session::new(SessionId::new("images"));
        session.append(SessionEvent::UserWithImages {
            text: "看图".into(),
            images: vec![pg_agent_core::ModelImage::new("image/png", "AAAA")],
        });
        let messages = messages(&session);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "看图");
    }

    #[test]
    fn rebuilds_peer_messages_with_sender_label() {
        let mut session = Session::new(SessionId::new("peer"));
        session.append(SessionEvent::PeerMessage {
            message_id: 9,
            sender_employee_id: "GH-0003".into(),
            sender_name: "林知夏".into(),
            body: "最近有什么任务？".into(),
        });
        let messages = messages(&session);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, Role::Peer);
        assert_eq!(messages[0].peer_from.as_deref(), Some("林知夏"));
        assert_eq!(messages[0].text, "最近有什么任务？");
    }

    #[test]
    fn rebuilds_visible_messages_without_tool_logs() {
        let mut session = Session::new(SessionId::new("s"));
        session.append(SessionEvent::User {
            text: "招聘一名前端".into(),
        });
        session.append(SessionEvent::ToolCall {
            id: pg_agent_core::ToolCallId::generate(),
            name: "company.member.recruit".into(),
            arguments: serde_json::json!({}),
        });
        session.append(SessionEvent::ToolResult {
            call_id: pg_agent_core::ToolCallId::generate(),
            name: "company.member.recruit".into(),
            output: "{}".into(),
            ok: true,
        });
        session.append(SessionEvent::Assistant {
            text: "已完成招聘。".into(),
        });
        session.append(SessionEvent::User {
            text: "再招一个".into(),
        });
        session.append(SessionEvent::Assistant {
            text: "第一段".into(),
        });
        session.append(SessionEvent::Assistant {
            text: "第二段".into(),
        });
        let messages = messages(&session);
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].text, "招聘一名前端");
        assert_eq!(messages[1].text, "已完成招聘。");
        assert_eq!(messages[2].text, "再招一个");
        assert_eq!(messages[3].text, "第一段\n第二段");
    }
}
