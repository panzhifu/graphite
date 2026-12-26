//! Coding-agent developer backends used by Graphite's company workbench.
//!
//! The adapter owns only process orchestration and normalized events. It never
//! touches Graphite documents, company data or permissions; callers decide
//! which workspace and backend to run and how to review the result.

mod pi;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub use pi::PiBackend;

/// A cheap cancellation handle shared with the caller.
#[derive(Clone, Debug, Default)]
pub struct CancelSignal(Arc<AtomicBool>);

impl CancelSignal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// One coding task sent to an external developer backend.
#[derive(Debug, Clone)]
pub struct DeveloperRequest {
    pub workspace: PathBuf,
    pub prompt: String,
    /// Resume an existing backend session when the backend supports it.
    pub session_id: Option<String>,
    /// Persist a new backend session even when `session_id` is absent.
    pub persist_session: bool,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub thinking: Option<String>,
    /// Explicit tool allowlist; `None` leaves the backend default.
    pub tools: Option<Vec<String>>,
    /// Allow loading project-local backend configuration/resources.
    pub trust_project: bool,
    pub load_extensions: bool,
    pub load_mcp: bool,
    pub load_skills: bool,
    pub timeout: Option<Duration>,
    pub cancel: Option<CancelSignal>,
}

impl DeveloperRequest {
    pub fn new(workspace: impl Into<PathBuf>, prompt: impl Into<String>) -> Self {
        Self {
            workspace: workspace.into(),
            prompt: prompt.into(),
            session_id: None,
            persist_session: false,
            model: None,
            provider: None,
            thinking: None,
            tools: None,
            trust_project: false,
            load_extensions: false,
            load_mcp: false,
            load_skills: true,
            timeout: None,
            cancel: None,
        }
    }
}

/// Normalized progress events from a developer backend.
#[derive(Debug, Clone, PartialEq)]
pub enum DeveloperEvent {
    Session {
        id: String,
        cwd: Option<PathBuf>,
    },
    AgentStart,
    TextDelta(String),
    AssistantMessage {
        text: String,
    },
    ToolStart {
        id: String,
        name: String,
        arguments: serde_json::Value,
    },
    ToolEnd {
        id: String,
        name: String,
        ok: bool,
        duration_ms: Option<u64>,
    },
    AgentSettled {
        aborted: bool,
    },
}

/// Successful backend run.
#[derive(Debug, Clone, PartialEq)]
pub struct DeveloperResult {
    pub backend: String,
    pub session_id: Option<String>,
    pub final_text: String,
    pub exit_code: Option<i32>,
    pub aborted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeveloperError {
    InvalidRequest(String),
    WorkspaceMissing(PathBuf),
    Spawn(String),
    Protocol(String),
    Process { code: Option<i32>, stderr: String },
    Failed(String),
    Cancelled,
    Timeout(Duration),
    Io(String),
}

impl std::fmt::Display for DeveloperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest(message) => write!(f, "invalid developer request: {message}"),
            Self::WorkspaceMissing(path) => {
                write!(f, "workspace directory does not exist: {}", path.display())
            }
            Self::Spawn(message) => write!(f, "failed to start developer backend: {message}"),
            Self::Protocol(message) => write!(f, "invalid backend protocol output: {message}"),
            Self::Process { code, stderr } => {
                let code = code.map_or_else(|| "unknown".to_string(), |c| c.to_string());
                if stderr.trim().is_empty() {
                    write!(f, "developer backend exited with status {code}")
                } else {
                    write!(f, "developer backend exited with status {code}: {stderr}")
                }
            }
            Self::Failed(message) => write!(f, "developer backend failed: {message}"),
            Self::Cancelled => f.write_str("developer backend cancelled"),
            Self::Timeout(duration) => {
                write!(f, "developer backend timed out after {duration:?}")
            }
            Self::Io(message) => write!(f, "developer backend I/O error: {message}"),
        }
    }
}

impl std::error::Error for DeveloperError {}

impl From<std::io::Error> for DeveloperError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// A replaceable external coding backend (Pi, Codex, Claude Code, native later).
pub trait DeveloperBackend: Send + Sync {
    fn id(&self) -> &'static str;

    /// Run one task to completion. Events are delivered synchronously in order;
    /// returning early with an error still leaves the child process terminated.
    fn run(
        &self,
        request: &DeveloperRequest,
        on_event: &mut dyn FnMut(DeveloperEvent),
    ) -> Result<DeveloperResult, DeveloperError>;
}
