//! Chat event, tool activity and approval types.

use super::images::ChatImage;
use pg_agent_core::{
    AgentError, AgentResult, ApprovalResolver, CancellationToken, Interjection, InterjectionId,
    Session, TurnEndReason,
};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    User,
    Assistant,
    Peer,
}

pub(super) struct ChatMessage {
    pub(super) role: Role,
    pub(super) text: String,
    pub(super) reasoning: String,
    pub(super) images: Vec<ChatImage>,
    /// Sender of replayed peer messages; the unified timeline reads the bus.
    #[allow(dead_code)]
    pub(super) peer_from: Option<String>,
    pub(super) tools: Vec<ChatToolCall>,
    pub(super) at: Option<i64>,
    /// True for an optimistic user bubble whose interjection has not reached
    /// the model's next step boundary yet.
    pub(super) pending: bool,
}

pub(super) fn now_secs() -> Option<i64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolCallStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChatToolCall {
    pub(super) name: String,
    pub(super) summary: String,
    pub(super) arguments: String,
    pub(super) output: String,
    pub(super) progress: String,
    pub(super) status: ToolCallStatus,
}

impl ChatToolCall {
    pub(super) fn new(name: String, arguments: &serde_json::Value) -> Self {
        let summary = tool_argument_summary(arguments);
        let arguments = serde_json::to_string_pretty(arguments).unwrap_or_else(|_| "{}".to_owned());
        Self {
            name,
            summary,
            arguments,
            output: String::new(),
            progress: String::new(),
            status: ToolCallStatus::Running,
        }
    }

    pub(super) fn finish(&mut self, ok: bool, output: String) {
        self.output = output;
        self.status = if ok {
            ToolCallStatus::Succeeded
        } else {
            ToolCallStatus::Failed
        };
    }
}

pub(super) fn assistant_message_mut(messages: &mut Vec<ChatMessage>) -> &mut ChatMessage {
    if !messages
        .last()
        .is_some_and(|message| message.role == Role::Assistant)
    {
        messages.push(ChatMessage {
            role: Role::Assistant,
            text: String::new(),
            reasoning: String::new(),
            images: Vec::new(),
            peer_from: None,
            tools: Vec::new(),
            at: now_secs(),
            pending: false,
        });
    }
    messages
        .last_mut()
        .expect("assistant message was just ensured")
}

pub(super) fn record_tool_progress(message: &mut ChatMessage, name: &str, progress: String) {
    let index = message
        .tools
        .iter()
        .rposition(|tool| tool.status == ToolCallStatus::Running && tool.name == name)
        .or_else(|| {
            message
                .tools
                .iter()
                .rposition(|tool| tool.status == ToolCallStatus::Running)
        });
    if let Some(index) = index {
        message.tools[index].progress = progress;
    }
}

pub(super) fn record_tool_result(message: &mut ChatMessage, name: &str, ok: bool, output: String) {
    let index = message
        .tools
        .iter()
        .rposition(|tool| tool.status == ToolCallStatus::Running && tool.name == name)
        .or_else(|| {
            message
                .tools
                .iter()
                .rposition(|tool| tool.status == ToolCallStatus::Running)
        });
    if let Some(index) = index {
        message.tools[index].finish(ok, output);
    }
}

pub(super) fn mark_unfinished_tools(messages: &mut [ChatMessage], reason: &str) {
    for message in messages {
        for tool in &mut message.tools {
            if tool.status == ToolCallStatus::Running {
                tool.finish(false, reason.to_owned());
            }
        }
    }
}

fn tool_argument_summary(arguments: &serde_json::Value) -> String {
    if let Some(object) = arguments.as_object() {
        for key in [
            "command",
            "path",
            "file",
            "pattern",
            "query",
            "project_id",
            "name",
            "action",
        ] {
            if let Some(value) = object.get(key).and_then(serde_json::Value::as_str) {
                let mut summary = value.to_owned();
                if key == "command"
                    && let Some(workdir) = object
                        .get("workdir")
                        .and_then(serde_json::Value::as_str)
                        .filter(|workdir| !workdir.is_empty())
                {
                    summary = format!("{summary}  @ {workdir}");
                }
                return truncate_chars(&summary, 80);
            }
        }
    }
    truncate_chars(&arguments.to_string(), 80)
}

#[derive(Clone)]
pub(super) struct ChatTarget {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) title: String,
    pub(super) department: String,
    pub(super) role_ids: Vec<String>,
    pub(super) skills: Vec<String>,
}

pub(super) fn error_message(error: &AgentError) -> String {
    format!("对话失败 · {error}")
}

pub(super) struct PendingApproval {
    #[allow(dead_code)]
    pub(super) id: u64,
    pub(super) agent: Option<String>,
    pub(super) tool: String,
    pub(super) arguments: String,
    pub(super) reply: mpsc::Sender<bool>,
}

pub(super) enum ChatEvent {
    Delta(String),
    Reasoning(String),
    ToolCall {
        name: String,
        arguments: serde_json::Value,
    },
    ToolResult {
        name: String,
        ok: bool,
        output: String,
    },
    ToolProgress {
        name: String,
        progress: String,
    },
    InterjectionsDelivered {
        items: Vec<(InterjectionId, Interjection)>,
    },
    Approval {
        id: u64,
        agent: Option<String>,
        tool: String,
        arguments: String,
        reply: mpsc::Sender<bool>,
    },
    Finished(Box<Session>, AgentResult<TurnEndReason>, Option<String>),
    Failed(String),
}

static NEXT_APPROVAL: AtomicU64 = AtomicU64::new(1);

/// Shell commands allowed by the command policy skip the human approval prompt;
/// denied commands are rejected deterministically without prompting.
pub(super) fn shell_policy_decision(
    tool: &str,
    arguments: &serde_json::Value,
) -> Option<pg_shell::ShellDecision> {
    if !matches!(tool, "developer.shell" | "developer.terminal.send") {
        return None;
    }
    let command = arguments
        .get("command")
        .and_then(serde_json::Value::as_str)?;
    Some(pg_shell::ShellPolicy::default().evaluate(command))
}

pub(super) fn auto_permitted(tool: &str, arguments: &serde_json::Value) -> bool {
    if tool == "developer.worktree" {
        let action = arguments
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        return matches!(action, "create" | "list" | "review" | "prepare");
    }
    false
}

/// Automatic shell decision shared by interactive and background turns.
/// `Some(true)` allows without asking, `Some(false)` denies, `None` falls back
/// to the non-shell automatic/human approval path.
pub(super) fn shell_auto_decision(
    tool: &str,
    arguments: &serde_json::Value,
    sandbox_first: bool,
) -> Option<bool> {
    match shell_policy_decision(tool, arguments)? {
        pg_shell::ShellDecision::Allow => Some(true),
        pg_shell::ShellDecision::Deny => Some(false),
        pg_shell::ShellDecision::Ask
            if sandbox_first && matches!(tool, "developer.shell" | "developer.terminal.send") =>
        {
            Some(true)
        }
        pg_shell::ShellDecision::Ask => None,
    }
}

pub(super) fn request_human_approval(
    events: &async_channel::Sender<ChatEvent>,
    cancel: &CancellationToken,
    agent: Option<&str>,
    tool: &str,
    arguments: &serde_json::Value,
) -> AgentResult<bool> {
    let (reply, rx) = mpsc::channel();
    let id = NEXT_APPROVAL.fetch_add(1, Ordering::Relaxed);
    let sent = events.send_blocking(ChatEvent::Approval {
        id,
        agent: agent.map(str::to_owned),
        tool: tool.to_owned(),
        arguments: serde_json::to_string_pretty(arguments).unwrap_or_else(|_| "{}".into()),
        reply,
    });
    if sent.is_err() {
        return Ok(false);
    }
    loop {
        if cancel.is_cancelled() {
            return Ok(false);
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(decision) => return Ok(decision),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(false),
        }
    }
}

pub(super) struct ChatApproval {
    pub(super) events: async_channel::Sender<ChatEvent>,
    pub(super) cancel: CancellationToken,
    pub(super) agent: Option<String>,
    /// When a real OS sandbox confines shell writes to the workspace, ordinary
    /// shell commands run without per-command prompts; ShellPolicy::Deny still
    /// rejects dangerous commands deterministically.
    pub(super) sandbox_first: bool,
}

impl ApprovalResolver for ChatApproval {
    fn approve(&self, tool: &str, arguments: &serde_json::Value) -> AgentResult<bool> {
        if let Some(allowed) = shell_auto_decision(tool, arguments, self.sandbox_first) {
            return Ok(allowed);
        }
        if auto_permitted(tool, arguments) {
            return Ok(true);
        }
        request_human_approval(
            &self.events,
            &self.cancel,
            self.agent.as_deref(),
            tool,
            arguments,
        )
    }

    fn approve_explicit(&self, tool: &str, arguments: &serde_json::Value) -> AgentResult<bool> {
        request_human_approval(
            &self.events,
            &self.cancel,
            self.agent.as_deref(),
            tool,
            arguments,
        )
    }

    fn approve_explicit_for(
        &self,
        agent: &str,
        tool: &str,
        arguments: &serde_json::Value,
        cancellation: &CancellationToken,
    ) -> AgentResult<bool> {
        request_human_approval(&self.events, cancellation, Some(agent), tool, arguments)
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shell_policy_skips_prompt_for_safe_commands_and_rejects_denied() {
        assert_eq!(
            shell_policy_decision("developer.shell", &json!({"command": "git status"})),
            Some(pg_shell::ShellDecision::Allow)
        );
        assert_eq!(
            shell_policy_decision("developer.shell", &json!({"command": "rm -rf /"})),
            Some(pg_shell::ShellDecision::Deny)
        );
        assert_eq!(
            shell_policy_decision("developer.shell", &json!({"command": "cargo test"})),
            Some(pg_shell::ShellDecision::Ask)
        );
        assert_eq!(
            shell_policy_decision("developer.terminal.send", &json!({"command": "ls"})),
            Some(pg_shell::ShellDecision::Allow)
        );
        assert_eq!(
            shell_policy_decision("developer.terminal.send", &json!({"command": "rm -rf /"})),
            Some(pg_shell::ShellDecision::Deny)
        );
        assert_eq!(
            shell_policy_decision("company.permission", &json!({})),
            None
        );
        assert!(!auto_permitted(
            "developer.shell",
            &json!({"command": "git status"})
        ));
        assert!(auto_permitted(
            "developer.worktree",
            &json!({"action": "create"})
        ));
    }
}

#[cfg(test)]
mod sandbox_first_tests {
    use super::*;
    use pg_agent_core::ApprovalResolver;
    use serde_json::json;

    fn approval(sandbox_first: bool) -> ChatApproval {
        let (events, _rx) = async_channel::unbounded();
        ChatApproval {
            events,
            cancel: CancellationToken::default(),
            agent: None,
            sandbox_first,
        }
    }

    #[test]
    fn sandbox_first_auto_allows_ordinary_shell_but_keeps_deny() {
        let args = json!({"workspace": "/tmp/p", "command": "cargo test"});
        assert!(approval(true).approve("developer.shell", &args).unwrap());
        assert!(
            !approval(false)
                .approve("developer.shell", &args)
                .unwrap_or(false)
        );
        let dangerous = json!({"workspace": "/tmp/p", "command": "sudo rm file"});
        assert!(
            !approval(true)
                .approve("developer.shell", &dangerous)
                .unwrap()
        );
        let sandbox_set = json!({"mode": "danger-full-access"});
        // Not a shell command in the auto-approve set; without an answerer it
        // is denied rather than silently allowed.
        assert!(
            !approval(true)
                .approve("developer.sandbox.set", &sandbox_set)
                .unwrap()
        );
    }
}
