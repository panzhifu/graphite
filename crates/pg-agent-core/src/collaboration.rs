//! A supervisor lives for one lead turn. Only the inert transcript and roster
//! survive it. Neither model handles nor host permissions are deserialized.
mod delegated;
mod history;
mod runtime;
mod tools;

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{AgentStreamEvent, Session, SessionId, ToolDispatcher, ToolSpec};

use delegated::Delegated;
pub(crate) use history::Snapshot;
pub(crate) use runtime::{Member, Supervisor};
pub use tools::CollaborationTool;

const LEAD: &str = "lead";
const MAX_MEMBERS: usize = 8; // excludes the lead
const MAX_DEPTH: usize = 3;
const MAX_CHILDREN: usize = 4;
const MAX_RUNS: usize = 4; // per member per lead turn
const MAX_QUEUE: usize = 16; // terminal notices have separate reserved capacity
const MAX_DESCRIPTION: usize = 96; // Unicode scalar values
const MAX_TEXT: usize = 4096; // UTF-8 bytes
const MAX_WAIT_MS: u64 = 30_000;
const MAX_EVENTS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ScopeId(String);

impl ScopeId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub(crate) fn valid(&self) -> bool {
        !self.0.trim().is_empty() && self.0.len() <= 256 && !self.0.chars().any(char::is_control)
    }
}
impl From<String> for ScopeId {
    fn from(value: String) -> Self {
        Self(value)
    }
}
impl From<&str> for ScopeId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

type DispatcherFactory = dyn Fn(&AgentInfo) -> Box<dyn ToolDispatcher> + Send + Sync;
type ChildAccess = dyn Fn(&AgentInfo, &ToolSpec) -> bool + Send + Sync;
type DeliveryPolicy = dyn Fn(&AgentInfo, &AgentInfo, &str) -> bool + Send + Sync;

/// Capture a frozen view for this turn. The factory must bind each dispatcher
/// to the supplied member and omit plugins and mutation capabilities.
#[derive(Clone)]
pub struct Collaboration {
    provider: String,
    scope: ScopeId,
    tools: Arc<DispatcherFactory>,
    access: Arc<ChildAccess>,
    delivery: Arc<DeliveryPolicy>,
    observer: Option<Arc<dyn Fn(CollaborationEvent) + Send + Sync>>,
}

impl Collaboration {
    pub fn new(
        scope: impl Into<ScopeId>,
        provider: impl Into<String>,
        child_tools: impl Fn(&AgentInfo) -> Box<dyn ToolDispatcher> + Send + Sync + 'static,
    ) -> Self {
        Self {
            scope: scope.into(),
            access: Arc::new(|_, spec| {
                CollaborationTool::ALL
                    .iter()
                    .any(|tool| tool.spec() == *spec)
            }),
            delivery: Arc::new(|_, _, _| true),
            provider: provider.into(),
            tools: Arc::new(child_tools),
            observer: None,
        }
    }

    pub fn scope(&self) -> &ScopeId {
        &self.scope
    }

    /// Further restrict delegation or explicitly permit host read queries.
    pub fn with_child_access(
        mut self,
        allow: impl Fn(&AgentInfo, &ToolSpec) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.access = Arc::new(allow);
        self
    }

    pub fn with_delivery_policy(
        mut self,
        allow: impl Fn(&AgentInfo, &AgentInfo, &str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.delivery = Arc::new(allow);
        self
    }

    /// Called from multiple threads. Forward events without blocking.
    pub fn with_observer(
        mut self,
        observer: impl Fn(CollaborationEvent) + Send + Sync + 'static,
    ) -> Self {
        self.observer = Some(Arc::new(observer));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Running,
    Waiting,
    Idle,
    Failed,
    Cancelled,
    MaxSteps,
}

impl AgentStatus {
    fn active(self) -> bool {
        matches!(self, Self::Running | Self::Waiting)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentInfo {
    pub path: String,
    /// Public role label, never inferred from the private task prompt.
    pub description: String,
    pub parent: Option<String>,
    pub session_id: SessionId,
    pub status: AgentStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentMessageKind {
    Task,
    Message,
    Completed,
    Failed,
    Cancelled,
    MaxSteps,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentMessage {
    /// Unique within the root session.
    pub id: u64,
    pub from: String,
    pub to: String,
    pub kind: AgentMessageKind,
    pub text: String,
}

/// Only status and message events are retained. Token deltas and tool
/// arguments from the child stream are live-only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollaborationEvent {
    Status(AgentInfo),
    Message(AgentMessage),
    #[serde(skip)]
    Stream {
        agent: String,
        event: AgentStreamEvent,
    },
}

impl Session {
    pub fn agents(&self) -> &[AgentInfo] {
        self.collaboration.as_ref().map_or(&[], |s| &s.agents)
    }

    pub fn collaboration_events(&self) -> &[CollaborationEvent] {
        self.collaboration.as_ref().map_or(&[], |s| &s.events)
    }
}

fn description_valid(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= MAX_DESCRIPTION
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn name_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name != LEAD
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or(LEAD, |(parent, _)| parent)
}

fn descendant(path: &str, ancestor: &str) -> bool {
    path != LEAD
        && (ancestor == LEAD
            || path
                .strip_prefix(ancestor)
                .is_some_and(|s| s.starts_with('/')))
}

fn limited(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_TEXT)]
}
