//! Chat event, tool activity and approval types.

use pg_agent_core::{AgentError, AgentResult, ApprovalResolver, CancellationToken, Session};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::time::Duration;

pub(super) const VOICE_CREDENTIAL_KEY: &str = "graphite://voice/cloud";

pub(super) fn ai_credential_key(provider: &str) -> String {
    match provider {
        pg_config::AI_PROVIDER_DEEPSEEK => "graphite://agent/deepseek".into(),
        other => format!("graphite://agent/{other}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    User,
    Assistant,
}

pub(super) struct ChatMessage {
    pub(super) role: Role,
    pub(super) text: String,
    pub(super) reasoning: String,
}

#[derive(Clone)]
pub(super) struct ChatTarget {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) title: String,
    pub(super) department: String,
    pub(super) skills: Vec<String>,
}

pub(super) fn system_prompt(target: &ChatTarget) -> String {
    let skills = if target.skills.is_empty() {
        "暂无".to_owned()
    } else {
        target.skills.join("、")
    };
    format!(
        "你是「{}」，公司中的{}，归属部门：{}。\n职责与描述：{}\n技能：{}\n可以使用已授权的公司任务、文档、权限与其他工具；工具失败或被拒绝时，根据返回结果继续处理。请用中文简洁回答，专注当前任务。",
        target.name, target.title, target.department, target.title, skills
    )
}

pub(super) fn error_message(error: &AgentError) -> String {
    format!("对话失败 · {error}")
}

pub(super) struct ChatTool {
    pub(super) name: String,
    pub(super) arguments: String,
    pub(super) ok: Option<bool>,
    pub(super) output: String,
}

pub(super) struct PendingApproval {
    #[allow(dead_code)]
    pub(super) id: u64,
    pub(super) tool: String,
    pub(super) arguments: String,
    pub(super) reply: mpsc::Sender<bool>,
}

pub(super) enum ChatEvent {
    Delta(String),
    Reasoning(String),
    ToolCall {
        name: String,
        arguments: String,
    },
    ToolResult {
        name: String,
        ok: bool,
        output: String,
    },
    Approval {
        id: u64,
        tool: String,
        arguments: String,
        reply: mpsc::Sender<bool>,
    },
    Finished(Box<Session>, AgentResult<()>),
    Failed(String),
}

static NEXT_APPROVAL: AtomicU64 = AtomicU64::new(1);

pub(super) struct ChatApproval {
    pub(super) events: async_channel::Sender<ChatEvent>,
    pub(super) cancel: CancellationToken,
}

impl ApprovalResolver for ChatApproval {
    fn approve(&self, tool: &str, arguments: &serde_json::Value) -> AgentResult<bool> {
        if tool == "developer.worktree" {
            let action = arguments
                .get("action")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if matches!(action, "create" | "list" | "review" | "prepare") {
                return Ok(true);
            }
        }
        let (reply, rx) = mpsc::channel();
        let id = NEXT_APPROVAL.fetch_add(1, Ordering::Relaxed);
        self.events
            .send_blocking(ChatEvent::Approval {
                id,
                tool: tool.to_owned(),
                arguments: serde_json::to_string_pretty(arguments).unwrap_or_else(|_| "{}".into()),
                reply,
            })
            .map_err(|_| AgentError::Cancelled)?;
        loop {
            if self.cancel.is_cancelled() {
                return Ok(false);
            }
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(decision) => return Ok(decision),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(false),
            }
        }
    }
}

pub(super) fn truncate_chars(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let truncated: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}
