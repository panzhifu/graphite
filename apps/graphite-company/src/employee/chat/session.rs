//! Persistent per-employee chat sessions stored as JSONL under
//! `agent-company/employee-sessions/<employee_id>/`.

use super::super::EmployeeView;
use super::approval::{
    ChatMessage, ChatSkillInvocation, ChatToolCall, Role, assistant_message_mut,
    mark_unfinished_tools, record_tool_result,
};
use super::history::InputHistory;
use super::images;
use super::message_panel;
use gpui_kit::Context;
use pg_agent_core::{Session, SessionEvent, SessionId, SessionStore};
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

pub(super) fn append_user_event(
    session: &mut Session,
    text: &str,
    images: &[pg_agent_core::ModelImage],
) {
    if images.is_empty() {
        session.append(SessionEvent::User {
            text: text.to_owned(),
        });
    } else {
        session.append(SessionEvent::UserWithImages {
            text: text.to_owned(),
            images: images.to_vec(),
        });
    }
}

pub(super) fn save_at(root: &Path, employee_id: &str, session: &Session) -> Result<(), String> {
    let dir = session_dir(root, employee_id)?;
    let store = SessionStore::new(dir);
    store.persist(session).map_err(|error| error.to_string())
}

/// Rebuild the visible chat bubbles from stored session events, including
/// each tool call's arguments, status and output.
pub(super) fn messages(session: &Session) -> Vec<ChatMessage> {
    let mut messages: Vec<ChatMessage> = Vec::new();
    for record in session.records() {
        let at = record.at;
        match &record.event {
            SessionEvent::User { text } => messages.push(ChatMessage {
                role: Role::User,
                text: text.clone(),
                reasoning: String::new(),
                images: Vec::new(),
                peer_from: None,
                tools: Vec::new(),
                skills: Vec::new(),
                at,
                pending: false,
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
                tools: Vec::new(),
                skills: Vec::new(),
                at,
                pending: false,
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
                        tools: Vec::new(),
                        skills: Vec::new(),
                        at,
                        pending: false,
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
                tools: Vec::new(),
                skills: Vec::new(),
                at,
                pending: false,
            }),
            SessionEvent::ToolCall {
                name, arguments, ..
            } => {
                let message = assistant_message_mut(&mut messages);
                message
                    .tools
                    .push(ChatToolCall::new(name.clone(), arguments));
            }
            SessionEvent::ToolResult {
                name, output, ok, ..
            } => {
                let message = assistant_message_mut(&mut messages);
                record_tool_result(message, name, *ok, output.clone());
            }
            SessionEvent::CommandContext {
                command,
                target,
                title,
                ..
            } => {
                let invocation = ChatSkillInvocation {
                    skill_id: target.clone(),
                    title: title.clone(),
                    command: command.clone(),
                };
                if let Some(message) = messages
                    .iter_mut()
                    .rev()
                    .find(|message| message.role == Role::User)
                {
                    message.skills.push(invocation);
                }
            }
            _ => {}
        }
    }
    mark_unfinished_tools(&mut messages, "未完成（回复已中断）");
    messages
}

impl EmployeeView {
    pub(super) fn load_chat_session_async(&mut self, employee_id: &str, cx: &mut Context<Self>) {
        self.chat.session_request = self.chat.session_request.wrapping_add(1);
        let request = self.chat.session_request;
        self.chat.loading_session = true;
        self.chat.error = None;
        self.chat.metrics_dirty = true;
        let id = employee_id.to_owned();
        cx.spawn(async move |weak, cx| {
            let (id, loaded) = cx
                .background_executor()
                .spawn(async move {
                    let result = load_latest(&id).map(|session| match session {
                        Some(session) => {
                            let messages = messages(&session);
                            let history = InputHistory::from_session(&session);
                            let floor = message_panel::session_timeline_floor(&session);
                            (messages, history, floor, session, None)
                        }
                        None => {
                            let fresh = Session::new(SessionId::generate());
                            let save_error = save(&id, &fresh).err();
                            (Vec::new(), InputHistory::default(), 0, fresh, save_error)
                        }
                    });
                    (id, result)
                })
                .await;
            let _ = weak.update(cx, |view, cx| {
                if view.chat.session_request != request
                    || view
                        .chat
                        .target
                        .as_ref()
                        .is_none_or(|target| target.id != id)
                {
                    return;
                }
                view.chat.loading_session = false;
                match loaded {
                    Ok((messages, history, floor, session, save_error)) => {
                        view.chat.messages = messages;
                        view.chat.history = history;
                        view.chat.message_floor_id = floor;
                        view.chat.message_entries.clear();
                        view.chat.session = session;
                        view.chat.metrics_dirty = true;
                        if let Some(error) = save_error {
                            view.chat.error = Some(format!("创建会话失败 · {error}"));
                        }
                    }
                    Err(error) => {
                        view.chat.error = Some(format!("读取历史会话失败 · {error}"));
                        view.chat.messages.clear();
                        view.chat.message_floor_id = 0;
                        view.chat.message_entries.clear();
                        view.chat.session = Session::new(SessionId::generate());
                        view.chat.metrics_dirty = true;
                    }
                }
                view.refresh_chat_timeline(cx);
                view.force_chat_bottom();
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_core::SessionId;

    #[test]
    fn replays_tool_calls_with_status_arguments_and_output() {
        let mut session = Session::new(SessionId::new("tools"));
        session.append(SessionEvent::User {
            text: "查看".into(),
        });
        let call_id = pg_agent_core::ToolCallId::new("call-1");
        session.append(SessionEvent::ToolCall {
            id: call_id.clone(),
            name: "developer.shell".into(),
            arguments: serde_json::json!({"command": "git status", "workdir": "repo"}),
        });
        session.append(SessionEvent::ToolResult {
            call_id,
            name: "developer.shell".into(),
            output: "clean".into(),
            ok: true,
        });
        session.append(SessionEvent::Assistant {
            text: "工作区干净".into(),
        });
        let messages = messages(&session);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, Role::User);
        let assistant = &messages[1];
        assert_eq!(assistant.role, Role::Assistant);
        assert_eq!(assistant.text, "工作区干净");
        assert_eq!(assistant.tools.len(), 1);
        assert_eq!(assistant.tools[0].name, "developer.shell");
        assert_eq!(assistant.tools[0].summary, "git status  @ repo");
        assert_eq!(
            assistant.tools[0].status,
            super::super::approval::ToolCallStatus::Succeeded
        );
        assert_eq!(assistant.tools[0].output, "clean");
    }

    #[test]
    fn replays_interrupted_tool_call_as_failed() {
        let mut session = Session::new(SessionId::new("interrupted"));
        session.append(SessionEvent::ToolCall {
            id: pg_agent_core::ToolCallId::new("call-1"),
            name: "developer.shell".into(),
            arguments: serde_json::json!({"command": "ls"}),
        });
        let messages = messages(&session);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "");
        assert_eq!(messages[0].tools.len(), 1);
        assert_eq!(
            messages[0].tools[0].status,
            super::super::approval::ToolCallStatus::Failed
        );
        assert!(messages[0].tools[0].output.contains("未完成"));
    }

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
    fn rebuilds_skill_badges_from_command_context() {
        let mut session = Session::new(SessionId::new("skills"));
        session.append(SessionEvent::User {
            text: "/rust-best-practices 检查这个 PR".into(),
        });
        session.append(SessionEvent::CommandContext {
            command: "skill".into(),
            target: "rust-best-practices".into(),
            title: "Rust 工程实践".into(),
            locator: "skill://rust-best-practices".into(),
            checksum: "abc123".into(),
            contents: "# Rust 工程实践".into(),
        });
        session.append(SessionEvent::Assistant {
            text: "已完成检查".into(),
        });
        let messages = messages(&session);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, Role::User);
        assert_eq!(messages[0].skills.len(), 1);
        assert_eq!(messages[0].skills[0].skill_id, "rust-best-practices");
        assert_eq!(messages[0].skills[0].title, "Rust 工程实践");
        assert_eq!(messages[0].skills[0].command, "skill");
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
