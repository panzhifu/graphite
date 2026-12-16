use std::{
    collections::HashMap,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AgentError, AgentResult};

pub const AGENT_SESSION_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    pub fn generate() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self(format!("session-{nanos}"))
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
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self(format!("call-{nanos}"))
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
    User {
        text: String,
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
    TurnEnd {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub seq: SessionSeq,
    pub event: SessionEvent,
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
        self.records.push(SessionRecord { seq, event });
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
        for record in &self.records {
            output.push_str(&serde_json::to_string(record)?);
            output.push('\n');
        }
        Ok(output)
    }

    pub fn from_jsonl(text: &str) -> AgentResult<Self> {
        let records: Vec<SessionRecord> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;

        let mut session = Self::new(SessionId::new("restored"));
        for record in records {
            if session.index.contains_key(&record.seq) {
                return Err(AgentError::InvalidEvent(format!(
                    "duplicate sequence {}",
                    record.seq.get()
                )));
            }
            let index = session.records.len();
            session.index.insert(record.seq, index);
            session.records.push(record);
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
        session.header.id = id;
        session.header.version = AGENT_SESSION_VERSION;
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
