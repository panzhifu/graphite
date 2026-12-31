//! External agent backend boundary.
//!
//! Company employees may either run Graphite's built-in `AgentLoop` or delegate
//! a turn to an external agent runtime (Claude Code, Codex, ACP). External
//! backends own their model loop and tools; the host keeps permissions, audit
//! and sandbox around the process, and this module normalizes their output back
//! into the append-only [`Session`] log and [`AgentStreamEvent`] stream.

mod acp;
mod claude_code;
mod codex;
mod form;
mod process;

pub use form::{
    BackendFormField, BackendFormOrigin, BackendFormRequest, BackendFormResponse,
    BackendInteraction,
};

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::error::{AgentError, AgentResult};
use crate::interjection::{Interjection, InterjectionBuffer, InterjectionId};
use crate::loop_engine::{TokenUsage, TurnEndReason};
use crate::permission::ApprovalResolver;
use crate::session::{Session, SessionEvent, ToolCallId};
use crate::streaming::AgentStreamEvent;
use crate::vision::ModelImage;

/// Wraps the resolved program and argv of an external agent process. Hosts use
/// this to apply their OS sandbox without teaching `pg-agent-core` about it.
pub type CommandWrapper =
    Arc<dyn Fn(&Path, Vec<OsString>) -> (PathBuf, Vec<OsString>) + Send + Sync>;

/// Selects which agent runtime executes an employee turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum AgentBackendKind {
    /// Graphite's own `AgentLoop` with HTTP model adapters and company tools.
    #[default]
    Builtin,
    /// Claude Code CLI (`claude -p --output-format stream-json`).
    ClaudeCode,
    /// Codex CLI (`codex exec --json`).
    Codex,
    /// Generic Agent Client Protocol agent over stdio JSON-RPC.
    Acp,
}

impl AgentBackendKind {
    pub const ALL: [Self; 4] = [Self::Builtin, Self::ClaudeCode, Self::Codex, Self::Acp];

    /// Parse a configured backend id. Empty input selects the built-in loop.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "builtin" | "built-in" | "internal" | "agent-loop" | "agentloop" => {
                Some(Self::Builtin)
            }
            "claude-code" | "claude_code" | "claude" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            "acp" | "acp-agent" => Some(Self::Acp),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Acp => "acp",
        }
    }

    pub fn is_external(self) -> bool {
        self != Self::Builtin
    }

    /// Executable used when the host leaves `AgentBackendSettings.command` empty.
    pub fn default_command(self) -> &'static str {
        match self {
            Self::Builtin => "",
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Acp => "",
        }
    }
}

impl std::fmt::Display for AgentBackendKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// External backend configuration resolved by the host from `AiConfig` and the
/// employee selection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentBackendSettings {
    pub kind: AgentBackendKind,
    /// Executable path or name; empty uses [`AgentBackendKind::default_command`].
    pub command: String,
    /// Extra arguments appended to the backend's own launch arguments.
    pub args: Vec<String>,
    /// Optional model override passed through to the external agent.
    pub model: Option<String>,
}

impl AgentBackendSettings {
    pub fn new(kind: AgentBackendKind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }

    pub fn with_command(mut self, command: impl Into<String>) -> Self {
        self.command = command.into();
        self
    }

    pub fn with_args(mut self, args: Vec<String>) -> Self {
        self.args = args;
        self
    }

    pub fn with_model(mut self, model: Option<String>) -> Self {
        self.model = model;
        self
    }

    pub(super) fn resolved_program(&self) -> AgentResult<String> {
        let configured = self.command.trim();
        if !configured.is_empty() {
            return Ok(configured.to_owned());
        }
        let default = self.kind.default_command();
        if default.is_empty() {
            return Err(AgentError::InvalidArguments(format!(
                "agent backend {} requires a command",
                self.kind
            )));
        }
        Ok(default.to_owned())
    }
}

/// Sandbox mode mirrored into backend launch arguments and process wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendSandboxMode {
    ReadOnly,
    #[default]
    WorkspaceWrite,
    DangerFullAccess,
}

impl BackendSandboxMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "read-only" | "readonly" => Some(Self::ReadOnly),
            "workspace-write" | "workspace" => Some(Self::WorkspaceWrite),
            "danger-full-access" | "danger" | "full" => Some(Self::DangerFullAccess),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }
}

/// One stdio MCP server the external agent should connect to for this turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendMcpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl BackendMcpServer {
    pub fn new(name: impl Into<String>, command: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            name: name.into(),
            command: command.into(),
            args,
            env: Vec::new(),
        }
    }

    pub fn with_env(mut self, env: Vec<(String, String)>) -> Self {
        self.env = env;
        self
    }
}

/// Opaque child handle returned by a host process spawner.
pub trait BackendChildHandle: Send {
    fn kill(&mut self);
    fn wait(&mut self) -> Option<i32>;
    fn try_wait(&mut self) -> Option<i32>;
}

/// Piped child process produced by a host spawner or the default std spawner.
pub struct BackendSpawnedProcess {
    pub stdin: Option<Box<dyn Write + Send>>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    pub child: Box<dyn BackendChildHandle>,
}

/// Host-provided process launcher (for example the Windows restricted-token sandbox).
pub trait BackendProcessSpawner: Send + Sync {
    fn spawn(
        &self,
        program: &Path,
        args: Vec<OsString>,
        cwd: &Path,
    ) -> AgentResult<BackendSpawnedProcess>;
}

/// Resolved host context for one external backend turn.
#[derive(Clone)]
pub struct BackendTurnRequest {
    pub workspace: PathBuf,
    pub prompt: String,
    pub system_prompt: Option<String>,
    /// User image attachments for this turn.
    pub images: Vec<ModelImage>,
    /// In-flight user interjections delivered while the external turn runs.
    pub interjections: Option<InterjectionBuffer>,
    /// Previous external session id to resume, if any.
    pub session_ref: Option<String>,
    /// Company permission mode: `ask` / `trust` / `readonly` / `deny` / `yolo`.
    pub permission_mode: String,
    pub sandbox_mode: BackendSandboxMode,
    /// Model label recorded in `SessionEvent::Usage`.
    pub model_label: String,
    /// Provider context window recorded in `SessionEvent::Usage`; 0 skips it.
    pub context_window: usize,
    /// Host OS sandbox wrapper applied to the child argv.
    pub command_wrapper: Option<CommandWrapper>,
    /// Permission prompt bridge used by protocols that can ask (ACP).
    pub approval: Option<Arc<dyn ApprovalResolver>>,
    /// Host-provided MCP servers (for example the Graphite company tool bridge).
    pub mcp_servers: Vec<BackendMcpServer>,
    /// Optional host process spawner (sandboxed child launch).
    pub spawner: Option<Arc<dyn BackendProcessSpawner>>,
    /// Optional host UI for structured form answers.
    pub interaction: Option<Arc<dyn BackendInteraction>>,
}

impl BackendTurnRequest {
    pub fn new(workspace: impl Into<PathBuf>, prompt: impl Into<String>) -> Self {
        Self {
            workspace: workspace.into(),
            prompt: prompt.into(),
            system_prompt: None,
            images: Vec::new(),
            interjections: None,
            session_ref: None,
            permission_mode: "ask".into(),
            sandbox_mode: BackendSandboxMode::WorkspaceWrite,
            model_label: String::new(),
            context_window: 0,
            command_wrapper: None,
            approval: None,
            mcp_servers: Vec::new(),
            spawner: None,
            interaction: None,
        }
    }

    pub fn with_system_prompt(mut self, prompt: Option<String>) -> Self {
        self.system_prompt = prompt;
        self
    }

    pub fn with_session_ref(mut self, session_ref: Option<String>) -> Self {
        self.session_ref = session_ref;
        self
    }

    pub fn with_permission_mode(mut self, mode: impl Into<String>) -> Self {
        self.permission_mode = mode.into();
        self
    }

    pub fn with_sandbox_mode(mut self, mode: BackendSandboxMode) -> Self {
        self.sandbox_mode = mode;
        self
    }

    pub fn with_usage(mut self, model_label: impl Into<String>, context_window: usize) -> Self {
        self.model_label = model_label.into();
        self.context_window = context_window;
        self
    }

    pub fn with_command_wrapper(mut self, wrapper: Option<CommandWrapper>) -> Self {
        self.command_wrapper = wrapper;
        self
    }

    pub fn with_approval(mut self, approval: Option<Arc<dyn ApprovalResolver>>) -> Self {
        self.approval = approval;
        self
    }

    pub fn with_mcp_servers(mut self, servers: Vec<BackendMcpServer>) -> Self {
        self.mcp_servers = servers;
        self
    }

    pub fn with_images(mut self, images: Vec<ModelImage>) -> Self {
        self.images = images;
        self
    }

    pub fn with_interjections(mut self, interjections: InterjectionBuffer) -> Self {
        self.interjections = Some(interjections);
        self
    }

    pub fn with_spawner(mut self, spawner: Option<Arc<dyn BackendProcessSpawner>>) -> Self {
        self.spawner = spawner;
        self
    }

    pub fn with_interaction(mut self, interaction: Option<Arc<dyn BackendInteraction>>) -> Self {
        self.interaction = interaction;
        self
    }
}

/// Normalized external backend event before it is written to the session log
/// and forwarded to the host's stream callback.
#[derive(Debug, Clone, PartialEq)]
pub enum BackendEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
    ToolResult {
        id: String,
        name: Option<String>,
        ok: bool,
        output: String,
    },
    Usage(TokenUsage),
    SessionRef(String),
    InterjectionsDelivered(Vec<(InterjectionId, Interjection)>),
}

/// One external agent runtime capable of executing a turn.
pub trait AgentBackend: Send + Sync {
    fn kind(&self) -> AgentBackendKind;

    fn run_turn(
        &self,
        request: &BackendTurnRequest,
        cancel: &CancellationToken,
        on_event: &mut dyn FnMut(BackendEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason>;
}

/// Build the external backend for `settings`. Builtin returns an error because
/// the host runs its own `AgentLoop` with host-owned model and tool config.
pub fn backend_for(settings: &AgentBackendSettings) -> AgentResult<Box<dyn AgentBackend>> {
    match settings.kind {
        AgentBackendKind::Builtin => Err(AgentError::InvalidArguments(
            "builtin AgentLoop is run by the host, not the external backend factory".into(),
        )),
        AgentBackendKind::ClaudeCode => Ok(Box::new(claude_code::ClaudeCodeBackend::new(
            settings.clone(),
        ))),
        AgentBackendKind::Codex => Ok(Box::new(codex::CodexBackend::new(settings.clone()))),
        AgentBackendKind::Acp => Ok(Box::new(acp::AcpBackend::new(settings.clone()))),
    }
}

/// Run one external backend turn and persist its normalized events into
/// `session`. The host must have appended the user or peer input event already.
pub fn run_external_turn(
    settings: &AgentBackendSettings,
    request: &BackendTurnRequest,
    session: &mut Session,
    cancel: &CancellationToken,
    on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
) -> AgentResult<TurnEndReason> {
    if cancel.is_cancelled() {
        return finish_turn(session, on_event, settings.kind, Err(AgentError::Cancelled));
    }
    let backend = backend_for(settings)?;
    let mut recorder = TurnRecorder::new(session, on_event, settings.kind, request);
    let result = backend.run_turn(request, cancel, &mut |event| recorder.record(event));
    recorder.flush_text()?;
    let reason = match &result {
        Ok(reason) => reason.clone(),
        Err(AgentError::Cancelled) => TurnEndReason::Cancelled,
        Err(_) => TurnEndReason::Error,
    };
    append_turn_end(recorder.session, &reason);
    let event_result = recorder.emit_turn_end(&reason);
    if result.is_ok() {
        event_result?;
    }
    result
}

fn finish_turn(
    session: &mut Session,
    on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
    _kind: AgentBackendKind,
    result: AgentResult<TurnEndReason>,
) -> AgentResult<TurnEndReason> {
    let reason = match &result {
        Ok(reason) => reason.clone(),
        Err(AgentError::Cancelled) => TurnEndReason::Cancelled,
        Err(_) => TurnEndReason::Error,
    };
    append_turn_end(session, &reason);
    let event_result = on_event(AgentStreamEvent::TurnEnd(reason));
    if result.is_ok() {
        event_result?;
    }
    result
}

pub(super) fn append_turn_end(session: &mut Session, reason: &TurnEndReason) {
    let text = match reason {
        TurnEndReason::Completed => "completed",
        TurnEndReason::MaxSteps => "max_steps",
        TurnEndReason::Cancelled => "cancelled",
        TurnEndReason::Stalled => "stalled",
        TurnEndReason::BudgetExhausted => "budget_exhausted",
        TurnEndReason::Error => "error",
        TurnEndReason::ContextOverflow => "context_overflow",
    };
    session.append(SessionEvent::TurnEnd {
        reason: text.to_owned(),
    });
}

struct TurnRecorder<'a> {
    session: &'a mut Session,
    on_event: &'a mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
    backend: AgentBackendKind,
    model_label: String,
    context_window: usize,
    pending_text: String,
    session_ref: Option<String>,
    tool_names: std::collections::HashMap<String, String>,
    recorded_usage: bool,
}

impl<'a> TurnRecorder<'a> {
    fn new(
        session: &'a mut Session,
        on_event: &'a mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        backend: AgentBackendKind,
        request: &BackendTurnRequest,
    ) -> Self {
        Self {
            session,
            on_event,
            backend,
            model_label: request.model_label.clone(),
            context_window: request.context_window,
            pending_text: String::new(),
            session_ref: request.session_ref.clone(),
            tool_names: std::collections::HashMap::new(),
            recorded_usage: false,
        }
    }

    fn record(&mut self, event: BackendEvent) -> AgentResult<()> {
        match event {
            BackendEvent::TextDelta(delta) => {
                if delta.is_empty() {
                    return Ok(());
                }
                self.pending_text.push_str(&delta);
                (self.on_event)(AgentStreamEvent::TextDelta(delta))
            }
            BackendEvent::ReasoningDelta(delta) => {
                if delta.is_empty() {
                    return Ok(());
                }
                (self.on_event)(AgentStreamEvent::ReasoningDelta(delta))
            }
            BackendEvent::ToolCall {
                id,
                name,
                arguments,
            } => {
                self.flush_text()?;
                self.tool_names.insert(id.clone(), name.clone());
                self.session.append(SessionEvent::ToolCall {
                    id: ToolCallId::new(id),
                    name: name.clone(),
                    arguments: arguments.clone(),
                });
                (self.on_event)(AgentStreamEvent::ToolCall { name, arguments })
            }
            BackendEvent::ToolResult {
                id,
                name,
                ok,
                output,
            } => {
                self.flush_text()?;
                let resolved = name
                    .or_else(|| self.tool_names.remove(&id))
                    .unwrap_or_else(|| "tool".to_owned());
                self.session.append(SessionEvent::ToolResult {
                    call_id: ToolCallId::new(id),
                    name: resolved.clone(),
                    output: output.clone(),
                    ok,
                });
                (self.on_event)(AgentStreamEvent::ToolResult {
                    name: resolved,
                    ok,
                    output,
                })
            }
            BackendEvent::Usage(usage) => {
                if self.recorded_usage || (self.context_window == 0 && usage.total() == 0) {
                    return Ok(());
                }
                self.recorded_usage = true;
                self.session.append(SessionEvent::Usage {
                    model: self.model_label.clone(),
                    context_window: self.context_window,
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    cache_read_tokens: usage.cache_read_tokens,
                    cache_write_tokens: usage.cache_write_tokens,
                    decode_ms: 0,
                    system_tokens: 0,
                    tools_tokens: 0,
                    message_tokens: usage.input_tokens,
                });
                Ok(())
            }
            BackendEvent::InterjectionsDelivered(items) => {
                self.flush_text()?;
                for (_, input) in &items {
                    let formatted = crate::format_interjection(&input.text);
                    if input.images.is_empty() {
                        self.session.append(SessionEvent::User { text: formatted });
                    } else {
                        self.session.append(SessionEvent::UserWithImages {
                            text: formatted,
                            images: input.images.clone(),
                        });
                    }
                }
                (self.on_event)(AgentStreamEvent::InterjectionsDelivered { items })
            }
            BackendEvent::SessionRef(session_id) => {
                if session_id.is_empty() || self.session_ref.as_deref() == Some(&session_id) {
                    return Ok(());
                }
                self.session_ref = Some(session_id.clone());
                self.session.append(SessionEvent::AgentBackendSession {
                    backend: self.backend.as_str().to_owned(),
                    session_id,
                });
                Ok(())
            }
        }
    }

    fn flush_text(&mut self) -> AgentResult<()> {
        if self.pending_text.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.pending_text);
        self.session.append(SessionEvent::Assistant { text });
        Ok(())
    }

    fn emit_turn_end(&mut self, reason: &TurnEndReason) -> AgentResult<()> {
        (self.on_event)(AgentStreamEvent::TurnEnd(reason.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_backend_kinds_and_aliases() {
        assert_eq!(AgentBackendKind::parse(""), Some(AgentBackendKind::Builtin));
        assert_eq!(
            AgentBackendKind::parse(" Builtin "),
            Some(AgentBackendKind::Builtin)
        );
        assert_eq!(
            AgentBackendKind::parse("claude-code"),
            Some(AgentBackendKind::ClaudeCode)
        );
        assert_eq!(
            AgentBackendKind::parse("CLAUDE"),
            Some(AgentBackendKind::ClaudeCode)
        );
        assert_eq!(
            AgentBackendKind::parse("codex"),
            Some(AgentBackendKind::Codex)
        );
        assert_eq!(AgentBackendKind::parse("acp"), Some(AgentBackendKind::Acp));
        assert_eq!(AgentBackendKind::parse("unknown"), None);
        assert!(!AgentBackendKind::Builtin.is_external());
        assert!(AgentBackendKind::Acp.is_external());
    }

    #[test]
    fn resolves_default_commands_and_requires_acp_command() {
        let claude = AgentBackendSettings::new(AgentBackendKind::ClaudeCode);
        assert_eq!(claude.resolved_program().unwrap(), "claude");
        let codex = AgentBackendSettings::new(AgentBackendKind::Codex);
        assert_eq!(codex.resolved_program().unwrap(), "codex");
        let acp = AgentBackendSettings::new(AgentBackendKind::Acp);
        assert!(acp.resolved_program().is_err());
        let custom = acp.with_command("/usr/bin/opencode");
        assert_eq!(custom.resolved_program().unwrap(), "/usr/bin/opencode");
    }

    #[test]
    fn sandbox_modes_round_trip() {
        for mode in [
            BackendSandboxMode::ReadOnly,
            BackendSandboxMode::WorkspaceWrite,
            BackendSandboxMode::DangerFullAccess,
        ] {
            assert_eq!(BackendSandboxMode::parse(mode.as_str()), Some(mode));
        }
        assert!(BackendSandboxMode::parse("full").is_some());
        assert!(BackendSandboxMode::parse("bogus").is_none());
    }

    #[test]
    fn recorder_persists_tool_usage_and_session_events() {
        let mut session = Session::new(crate::SessionId::generate());
        let mut streamed = Vec::new();
        let mut on_event = |event: AgentStreamEvent| {
            streamed.push(event);
            Ok(())
        };
        let request = BackendTurnRequest::new("/work", "hi")
            .with_usage("claude-sonnet", 200_000)
            .with_session_ref(None);
        let backend = AgentBackendKind::ClaudeCode;
        let mut recorder = TurnRecorder::new(&mut session, &mut on_event, backend, &request);
        recorder
            .record(BackendEvent::SessionRef("sess-1".into()))
            .unwrap();
        recorder
            .record(BackendEvent::TextDelta("hello ".into()))
            .unwrap();
        recorder
            .record(BackendEvent::TextDelta("world".into()))
            .unwrap();
        recorder
            .record(BackendEvent::ToolCall {
                id: "call-1".into(),
                name: "bash".into(),
                arguments: serde_json::json!({"command": "ls"}),
            })
            .unwrap();
        recorder
            .record(BackendEvent::ToolResult {
                id: "call-1".into(),
                name: None,
                ok: true,
                output: "ok".into(),
            })
            .unwrap();
        recorder
            .record(BackendEvent::Usage(TokenUsage {
                input_tokens: 10,
                output_tokens: 4,
                cache_read_tokens: 2,
                cache_write_tokens: 0,
            }))
            .unwrap();
        recorder.flush_text().unwrap();

        assert_eq!(
            session.latest_backend_session("claude-code"),
            Some("sess-1")
        );
        assert!(session.events().any(|event| matches!(
            event,
            SessionEvent::Assistant { text } if text == "hello world"
        )));
        assert!(session.events().any(|event| matches!(
            event,
            SessionEvent::ToolCall { name, .. } if name == "bash"
        )));
        assert!(session.events().any(|event| matches!(
            event,
            SessionEvent::ToolResult { name, ok, .. } if name == "bash" && *ok
        )));
        assert!(session.events().any(|event| matches!(
            event,
            SessionEvent::Usage {
                input_tokens: 10,
                output_tokens: 4,
                cache_read_tokens: 2,
                ..
            }
        )));
        assert!(
            streamed
                .iter()
                .all(|event| !matches!(event, AgentStreamEvent::TurnEnd(_)))
        );
        assert!(streamed.iter().any(|event| matches!(
            event,
            AgentStreamEvent::ToolResult { name, ok: true, .. } if name == "bash"
        )));
    }

    #[test]
    fn recorder_dedupes_session_ref_and_usage() {
        let mut session = Session::new(crate::SessionId::generate());
        let mut on_event = |_| Ok(());
        let request = BackendTurnRequest::new("/work", "hi")
            .with_usage("codex", 100_000)
            .with_session_ref(Some("sess-1".into()));
        let mut recorder = TurnRecorder::new(
            &mut session,
            &mut on_event,
            AgentBackendKind::Codex,
            &request,
        );
        recorder
            .record(BackendEvent::SessionRef("sess-1".into()))
            .unwrap();
        recorder
            .record(BackendEvent::SessionRef("sess-2".into()))
            .unwrap();
        let usage = TokenUsage {
            input_tokens: 5,
            output_tokens: 3,
            ..TokenUsage::default()
        };
        recorder.record(BackendEvent::Usage(usage.clone())).unwrap();
        recorder.record(BackendEvent::Usage(usage)).unwrap();
        assert_eq!(session.latest_backend_session("codex"), Some("sess-2"));
        let sessions = session
            .events()
            .filter(|event| matches!(event, SessionEvent::AgentBackendSession { .. }))
            .count();
        assert_eq!(sessions, 1);
        let usages = session
            .events()
            .filter(|event| matches!(event, SessionEvent::Usage { .. }))
            .count();
        assert_eq!(usages, 1);
    }

    #[test]
    fn run_external_turn_rejects_builtin_settings() {
        let mut session = Session::new(crate::SessionId::generate());
        let mut on_event = |_| Ok(());
        let cancel = CancellationToken::default();
        let settings = AgentBackendSettings::new(AgentBackendKind::Builtin);
        let request = BackendTurnRequest::new("/work", "hi");
        let error = run_external_turn(&settings, &request, &mut session, &cancel, &mut on_event)
            .unwrap_err();
        assert!(matches!(error, AgentError::InvalidArguments(_)));
    }
}
