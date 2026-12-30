use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{
    AgentInfo, AgentMessage, AgentMessageKind, CollaborationEvent, LEAD, MAX_CHILDREN, MAX_DEPTH,
    MAX_EVENTS, MAX_MEMBERS, MAX_QUEUE, MAX_RUNS, MAX_TEXT, ScopeId, description_valid, name_valid,
    parent,
};
use crate::{AgentError, AgentResult, Session, SessionEvent, SessionId};

const HISTORY_BYTES: usize = 256 * 1024;
const HISTORY_EVENTS: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub root: SessionId,
    #[serde(rename = "document")]
    pub scope: ScopeId,
    pub provider: String,
    pub agents: Vec<AgentInfo>,
    pub events: Vec<CollaborationEvent>,
    pub histories: BTreeMap<String, Vec<SessionEvent>>,
    pub last_id: u64,
}

fn invalid() -> AgentError {
    AgentError::InvalidEvent("invalid collaboration snapshot".into())
}

impl Session {
    /// Check a loaded snapshot before displaying history or continuing a turn.
    /// Loading already validated its contents. This reads only the scope fields
    /// and accepts ordinary histories that predate collaboration.
    pub fn check_collaboration_scope(&self, scope: &ScopeId, provider: &str) -> AgentResult<()> {
        let Some(snapshot) = &self.collaboration else {
            return Ok(());
        };
        if !snapshot.belongs_to(self) || &snapshot.scope != scope || snapshot.provider != provider {
            return Err(AgentError::InvalidEvent(
                "collaboration scope mismatch".into(),
            ));
        }
        Ok(())
    }
}

pub(super) fn validate_for_turn(
    session: &Session,
    scope: &ScopeId,
    provider: &str,
) -> AgentResult<()> {
    if session.header.parent_session.is_some()
        || session.header.delegation_depth != 0
        || !scope.valid()
        || !valid_key(provider)
        || !valid_key(session.id().as_str())
    {
        return Err(invalid());
    }
    if let Some(snapshot) = &session.collaboration {
        session.check_collaboration_scope(scope, provider)?;
        snapshot.validate(session)?;
    } else if session
        .events()
        .any(|e| matches!(e, SessionEvent::Inbox { .. }))
    {
        return Err(invalid());
    }
    Ok(())
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl Snapshot {
    fn belongs_to(&self, session: &Session) -> bool {
        &self.root == session.id()
            && session.header.parent_session.is_none()
            && session.header.delegation_depth == 0
    }

    pub(crate) fn validate(&self, session: &Session) -> AgentResult<()> {
        if !self.belongs_to(session)
            || !valid_key(self.root.as_str())
            || !self.scope.valid()
            || !valid_key(&self.provider)
            || self.agents.len() > MAX_MEMBERS + 1
            || self.agents.len() != self.histories.len() + 1
            || self.events.len() > MAX_EVENTS
            || self.last_id > u64::MAX / 2
        {
            return Err(invalid());
        }
        let mut ids = HashSet::new();
        let mut roster = HashMap::new();
        for info in &self.agents {
            let path = info.path.as_str();
            if !ids.insert(&info.session_id)
                || !valid_key(info.session_id.as_str())
                || !description_valid(&info.description)
                || roster.insert(path, info).is_some()
                || info.status.active()
            {
                return Err(invalid());
            }
            if path == LEAD {
                if info.parent.is_some() || info.session_id != self.root {
                    return Err(invalid());
                }
            } else if path.split('/').count() > MAX_DEPTH
                || !path.split('/').all(name_valid)
                || info.parent.as_deref() != Some(parent(path))
                || !self.histories.contains_key(path)
            {
                return Err(invalid());
            }
        }
        if !roster.contains_key(LEAD) || self.histories.contains_key(LEAD) {
            return Err(invalid());
        }
        for &path in roster.keys() {
            if !roster.contains_key(parent(path))
                || self
                    .agents
                    .iter()
                    .filter(|a| a.parent.as_deref() == Some(path))
                    .count()
                    > MAX_CHILDREN
            {
                return Err(invalid());
            }
        }
        let mut audit = HashMap::new();
        let mut previous = 0;
        for event in &self.events {
            match event {
                CollaborationEvent::Status(info) => {
                    let saved = roster.get(info.path.as_str()).ok_or_else(invalid)?;
                    if saved.session_id != info.session_id
                        || saved.parent != info.parent
                        || saved.description != info.description
                    {
                        return Err(invalid());
                    }
                }
                CollaborationEvent::Message(message) => {
                    self.check_message(message, &roster)?;
                    if message.id <= previous {
                        return Err(invalid());
                    }
                    previous = message.id;
                    audit.insert(message.id, message);
                }
                CollaborationEvent::Stream { .. } => return Err(invalid()),
            }
        }

        let mut delivered = HashSet::new();
        let mut check_inbox = |path: &str, messages: &[AgentMessage]| -> AgentResult<()> {
            if messages.is_empty() || messages.len() > MAX_QUEUE + MAX_MEMBERS * MAX_RUNS {
                return Err(invalid());
            }
            for msg in messages {
                self.check_message(msg, &roster)?;
                if msg.to != path
                    || !delivered.insert(msg.id)
                    || audit.get(&msg.id).is_some_and(|original| *original != msg)
                {
                    return Err(invalid());
                }
            }
            Ok(())
        };
        for event in session.events() {
            if let SessionEvent::Inbox { messages } = event {
                check_inbox(LEAD, messages)?;
            }
        }
        let mut calls = HashSet::new();
        for (path, history) in &self.histories {
            if history.len() > HISTORY_EVENTS || serde_json::to_vec(history)?.len() > HISTORY_BYTES
            {
                return Err(invalid());
            }
            let mut pending = None;
            for event in history {
                if let Some((id, tool)) = pending.take() {
                    if !matches!(event,SessionEvent::ToolResult { call_id, name, .. } if call_id==id && name==tool)
                    {
                        return Err(invalid());
                    }
                    continue;
                }
                match event {
                    SessionEvent::Inbox { messages } => check_inbox(path, messages)?,
                    SessionEvent::ToolCall { id, name, .. }
                        if valid_key(id.as_str()) && calls.insert(id) && !name.is_empty() =>
                    {
                        pending = Some((id, name));
                    }
                    SessionEvent::Assistant { .. } => {}
                    SessionEvent::TurnEnd { reason }
                        if matches!(
                            reason.as_str(),
                            "completed"
                                | "max_steps"
                                | "cancelled"
                                | "stalled"
                                | "error"
                                | "context_overflow"
                        ) => {}
                    _ => return Err(invalid()),
                }
            }
            if pending.is_some() {
                return Err(invalid());
            }
        }
        Ok(())
    }

    fn check_message(
        &self,
        msg: &AgentMessage,
        roster: &HashMap<&str, &AgentInfo>,
    ) -> AgentResult<()> {
        if msg.id == 0
            || msg.id > self.last_id
            || msg.from == msg.to
            || !roster.contains_key(msg.from.as_str())
            || !roster.contains_key(msg.to.as_str())
            || msg.text.len() > MAX_TEXT
            || msg.text.trim().is_empty()
        {
            return Err(invalid());
        }
        let routed = match msg.kind {
            AgentMessageKind::Message => true,
            AgentMessageKind::Task => msg.to != LEAD && parent(&msg.to) == msg.from,
            _ => msg.from != LEAD && (parent(&msg.from) == msg.to || msg.to == LEAD),
        };
        if !routed {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn restore(&self, info: &AgentInfo) -> Session {
        let parent_id = self
            .agents
            .iter()
            .find(|a| a.path == parent(&info.path))
            .map_or(&self.root, |a| &a.session_id);
        let mut session = Session::with_parent(
            info.session_id.clone(),
            parent_id.clone(),
            info.path.split('/').count() as u32,
        );
        for event in &self.histories[&info.path] {
            session.append(event.clone());
        }
        session
    }
}

/// Retain a bounded suffix of whole exchanges, even after an adapter or
/// host panic. A lone call is never turned into a pending action on reload.
pub(super) fn history(session: &Session) -> Vec<SessionEvent> {
    let events: Vec<_> = session.events().collect();
    let mut kept = Vec::new();
    let mut bytes: usize = 2;
    let mut end = events.len();
    while end > 0 {
        let mut start = end - 1;
        match events[start] {
            SessionEvent::ToolResult { call_id, .. }
                if start > 0
                    && matches!(events[start-1], SessionEvent::ToolCall { id,.. } if id == call_id) =>
            {
                start -= 1
            }
            SessionEvent::ToolCall { .. } | SessionEvent::ToolResult { .. } => {
                end -= 1;
                continue;
            }
            _ => {}
        }
        let group = &events[start..end];
        let size = serde_json::to_vec(group).map_or(usize::MAX, |s| s.len());
        if kept.len() + group.len() > HISTORY_EVENTS {
            break;
        }
        if bytes.saturating_add(size) <= HISTORY_BYTES {
            bytes += size;
            kept.extend(group.iter().rev().map(|e| (*e).clone()));
        }
        end = start;
    }
    kept.reverse();
    kept
}
