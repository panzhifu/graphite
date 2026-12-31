use std::{
    collections::HashMap,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AgentError, AgentResult};
use crate::{AgentMessage, ModelImage, collaboration::Snapshot};

pub const AGENT_SESSION_VERSION: u32 = 1;

fn unique_id(prefix: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos}-{sequence}")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    pub fn generate() -> Self {
        Self(unique_id("session"))
    }

    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionSeq(u64);

impl SessionSeq {
    pub const FIRST: Self = Self(0);

    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolCallId(String);

impl ToolCallId {
    pub fn generate() -> Self {
        Self(unique_id("call"))
    }

    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    /// Untrusted agent input, admitted only between complete model steps.
    Inbox {
        messages: Vec<AgentMessage>,
    },
    User {
        text: String,
    },
    /// A user message with one or more attached images.
    UserWithImages {
        text: String,
        images: Vec<ModelImage>,
    },
    Assistant {
        text: String,
    },
    ToolCall {
        id: ToolCallId,
        name: String,
        arguments: Value,
    },
    ToolResult {
        call_id: ToolCallId,
        name: String,
        output: String,
        ok: bool,
    },
    System {
        text: String,
    },
    /// Compaction checkpoint covering earlier history. `remote` carries an
    /// opaque provider-side checkpoint when the Responses backend compacted the
    /// history; `summary` holds a readable fallback summary for other models.
    Compaction {
        summary: String,
        first_kept_seq: u64,
        tokens_before: usize,
        remote: Option<crate::RemoteCompaction>,
    },
    /// An untrusted persistent message from another employee agent.
    PeerMessage {
        message_id: u64,
        sender_employee_id: String,
        sender_name: String,
        body: String,
    },
    /// Shell sandbox mode switched for this agent session (log-only; replay
    /// restores the effective mode when a session is loaded).
    SandboxMode {
        mode: String,
    },
    /// UI-only timeline baseline: a new chat session ignores peer messages
    /// with ids at or below this value. Never sent to the model.
    TimelineReset {
        message_id: i64,
    },
    /// Provider-reported usage sampled with the request that produced it,
    /// plus heuristic request breakdown for context-meter display.
    Usage {
        model: String,
        context_window: usize,
        input_tokens: usize,
        output_tokens: usize,
        #[serde(default)]
        cache_read_tokens: usize,
        #[serde(default)]
        cache_write_tokens: usize,
        #[serde(default)]
        decode_ms: u64,
        system_tokens: usize,
        tools_tokens: usize,
        message_tokens: usize,
    },
    TurnEnd {
        reason: String,
    },
    /// Deferred tools discovered by `tool_search` during this session.
    ToolsLoaded {
        tools: Vec<String>,
    },
    /// External agent backend session reference used to resume later turns.
    /// Log-only: context projection, token metering and compaction ignore it.
    AgentBackendSession {
        backend: String,
        session_id: String,
    },
    /// Reference content injected by an explicit user slash command (for
    /// example a skill invocation). Saved as a snapshot so later document edits
    /// do not change the historical turn.
    CommandContext {
        command: String,
        target: String,
        title: String,
        locator: String,
        checksum: String,
        contents: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub seq: SessionSeq,
    pub event: SessionEvent,
    /// Wall-clock seconds when this record was appended. Older JSONL records
    /// omit the field and deserialize as `None`.
    #[serde(default)]
    pub at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionHeader {
    pub version: u32,
    pub id: SessionId,
    #[serde(default)]
    pub parent_session: Option<SessionId>,
    #[serde(default)]
    pub delegation_depth: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub header: SessionHeader,
    pub(crate) collaboration: Option<Snapshot>,
    records: Vec<SessionRecord>,
    index: HashMap<SessionSeq, usize>,
}

impl Session {
    pub fn new(id: SessionId) -> Self {
        Self {
            header: SessionHeader {
                version: AGENT_SESSION_VERSION,
                id,
                parent_session: None,
                delegation_depth: 0,
            },
            collaboration: None,
            records: Vec::new(),
            index: HashMap::new(),
        }
    }

    pub fn with_parent(id: SessionId, parent: SessionId, delegation_depth: u32) -> Self {
        let mut session = Self::new(id);
        session.header.parent_session = Some(parent);
        session.header.delegation_depth = delegation_depth;
        session
    }

    pub fn id(&self) -> &SessionId {
        &self.header.id
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn records(&self) -> impl Iterator<Item = &SessionRecord> {
        self.records.iter()
    }

    pub fn events(&self) -> impl Iterator<Item = &SessionEvent> {
        self.records.iter().map(|record| &record.event)
    }

    /// Session-scoped deferred tool loadout. Loading is not inherited by new
    /// sessions or child sessions unless their history explicitly contains it.
    pub fn loaded_tools(&self) -> Vec<String> {
        let mut names = Vec::new();
        for event in self.events() {
            if let SessionEvent::ToolsLoaded { tools } = event {
                for name in tools {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
            }
        }
        names
    }

    /// Most recent external backend session id recorded for `backend`.
    pub fn latest_backend_session(&self, backend: &str) -> Option<&str> {
        self.events()
            .filter_map(|event| match event {
                SessionEvent::AgentBackendSession {
                    backend: kind,
                    session_id,
                } if kind == backend => Some(session_id.as_str()),
                _ => None,
            })
            .last()
    }

    pub fn last_seq(&self) -> Option<SessionSeq> {
        self.records.last().map(|record| record.seq)
    }

    pub fn append(&mut self, event: SessionEvent) -> SessionSeq {
        let seq = self
            .last_seq()
            .map(|seq| SessionSeq(seq.get() + 1))
            .unwrap_or(SessionSeq::FIRST);
        let index = self.records.len();
        self.index.insert(seq, index);
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .ok();
        self.records.push(SessionRecord { seq, event, at });
        seq
    }

    pub fn event(&self, seq: SessionSeq) -> Option<&SessionEvent> {
        self.index
            .get(&seq)
            .and_then(|index| self.records.get(*index))
            .map(|record| &record.event)
    }

    pub fn to_jsonl(&self) -> AgentResult<String> {
        let mut output = String::new();
        // Existing histories need no migration. New Inbox events require an
        // inbox-aware reader. Store one snapshot on the final record.
        #[derive(Serialize)]
        struct WithSnapshot<'a> {
            #[serde(flatten)]
            record: &'a SessionRecord,
            collaboration: &'a Snapshot,
        }
        if let Some(snapshot) = &self.collaboration {
            snapshot.validate(self)?;
        } else if self
            .events()
            .any(|e| matches!(e, SessionEvent::Inbox { .. }))
        {
            return Err(AgentError::InvalidEvent(
                "inbox without collaboration scope".into(),
            ));
        }
        for (i, record) in self.records.iter().enumerate() {
            if let Some(collaboration) = self.collaboration.as_ref().filter(|_| i + 1 == self.len())
            {
                output.push_str(&serde_json::to_string(&WithSnapshot {
                    record,
                    collaboration,
                })?);
            } else {
                output.push_str(&serde_json::to_string(record)?);
            }
            output.push('\n');
        }
        Ok(output)
    }

    pub fn from_jsonl(text: &str) -> AgentResult<Self> {
        #[derive(Deserialize)]
        struct StoredRecord {
            seq: SessionSeq,
            event: SessionEvent,
            #[serde(default)]
            at: Option<i64>,
            collaboration: Option<Snapshot>,
        }

        let mut session = Self::new(SessionId::new("restored"));
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            if session.collaboration.is_some() {
                return Err(AgentError::InvalidEvent("snapshot must be last".into()));
            }
            let StoredRecord {
                seq,
                event,
                at,
                collaboration,
            } = serde_json::from_str(line)?;
            session.collaboration = collaboration;
            let record = SessionRecord { seq, event, at };
            if record.seq.get() != session.len() as u64 {
                return Err(AgentError::InvalidEvent(format!(
                    "unexpected sequence {}",
                    record.seq.get()
                )));
            }
            let index = session.records.len();
            session.index.insert(record.seq, index);
            session.records.push(record);
        }
        if let Some(snapshot) = &session.collaboration {
            session.header.id = snapshot.root.clone();
            snapshot.validate(&session)?;
        } else if session
            .events()
            .any(|e| matches!(e, SessionEvent::Inbox { .. }))
        {
            return Err(AgentError::InvalidEvent(
                "inbox without collaboration scope".into(),
            ));
        }
        Ok(session)
    }

    pub fn save(&self, path: &Path) -> AgentResult<()> {
        use std::io::Write;
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(self.to_jsonl()?.as_bytes())?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn load(path: &Path, id: SessionId) -> AgentResult<Self> {
        let text = std::fs::read_to_string(path)?;
        let mut session = Self::from_jsonl(&text)?;
        if session.collaboration.is_some() && session.id() != &id {
            return Err(AgentError::InvalidEvent(
                "collaboration root mismatch".into(),
            ));
        }
        session.header.id = id;
        session.header.version = AGENT_SESSION_VERSION;
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_sequences_remain_appendable() {
        for seq in [0, 2, u64::MAX] {
            let first = r#"{"seq":0,"event":{"type":"user","text":"one"}}"#;
            let next = serde_json::json!({"seq":seq,"event":{"type":"user","text":"two"}});
            assert!(Session::from_jsonl(&format!("{first}\n{next}")).is_err());
        }
    }

    #[test]
    fn append_is_monotonic() {
        let mut session = Session::new(SessionId::new("s1"));
        let a = session.append(SessionEvent::User {
            text: "hello".into(),
        });
        let b = session.append(SessionEvent::Assistant { text: "hi".into() });

        assert_eq!(a.get(), 0);
        assert_eq!(b.get(), 1);
        assert_eq!(
            session.event(a),
            Some(&SessionEvent::User {
                text: "hello".into()
            })
        );
    }

    #[test]
    fn sandbox_mode_event_round_trips() {
        let mut session = Session::new(SessionId::new("s1"));
        session.append(SessionEvent::SandboxMode {
            mode: "read-only".into(),
        });
        let jsonl = session.to_jsonl().unwrap();
        let loaded = Session::from_jsonl(&jsonl).unwrap();
        assert!(loaded.events().any(|event| matches!(
            event,
            SessionEvent::SandboxMode { mode } if mode == "read-only"
        )));
    }

    #[test]
    fn jsonl_round_trip() {
        let mut session = Session::new(SessionId::new("s1"));
        session.append(SessionEvent::User {
            text: "hello".into(),
        });
        session.append(SessionEvent::ToolResult {
            call_id: ToolCallId::new("c1"),
            name: "echo".into(),
            output: "ok".into(),
            ok: true,
        });

        let jsonl = session.to_jsonl().unwrap();
        let mut loaded = Session::from_jsonl(&jsonl).unwrap();
        loaded.header.id = session.header.id.clone();

        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded, session);
    }
}
