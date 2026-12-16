use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::{
    error::{AgentError, AgentResult},
    session::{Session, SessionId},
};

#[derive(Debug, Clone, PartialEq)]
pub struct SessionStore {
    dir: PathBuf,
    sessions: HashMap<SessionId, Session>,
}

impl SessionStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            sessions: HashMap::new(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn create(&mut self) -> Session {
        self.insert(Session::new(SessionId::generate()))
    }

    pub fn insert(&mut self, session: Session) -> Session {
        let id = session.header.id.clone();
        self.sessions.insert(id.clone(), session);
        self.sessions[&id].clone()
    }

    pub fn get(&self, id: &SessionId) -> Option<&Session> {
        self.sessions.get(id)
    }

    pub fn get_mut(&mut self, id: &SessionId) -> Option<&mut Session> {
        self.sessions.get_mut(id)
    }

    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.sessions.values()
    }

    pub fn session_ids(&self) -> impl Iterator<Item = &SessionId> {
        self.sessions.keys()
    }

    pub fn save(&self, id: &SessionId) -> AgentResult<()> {
        let session = self
            .sessions
            .get(id)
            .ok_or_else(|| AgentError::InvalidEvent(format!("unknown session: {}", id.as_str())))?;
        self.persist(session)
    }

    pub fn persist(&self, session: &Session) -> AgentResult<()> {
        fs::create_dir_all(&self.dir)?;
        session.save(&self.path_for(session.id()))
    }

    pub fn read(&self, id: &SessionId) -> AgentResult<Session> {
        Session::load(&self.path_for(id), id.clone())
    }

    pub fn recent_ids(&self) -> AgentResult<Vec<SessionId>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(error) => return Err(error.into()),
        };
        let mut ids = vec![];
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|v| v.to_str()) != Some("jsonl")
                || !entry.file_type()?.is_file()
            {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                ids.push((
                    entry.metadata()?.modified()?,
                    SessionId::new(decode_file_name(stem)),
                ));
            }
        }
        ids.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.as_str().cmp(a.1.as_str())));
        Ok(ids.into_iter().map(|(_, id)| id).collect())
    }

    pub fn save_all(&self) -> AgentResult<()> {
        fs::create_dir_all(&self.dir)?;
        for id in self.sessions.keys() {
            self.save(id)?;
        }
        Ok(())
    }

    pub fn load(&mut self, id: &SessionId) -> AgentResult<()> {
        let session = self.read(id)?;
        self.sessions.insert(id.clone(), session);
        Ok(())
    }

    pub fn load_all(&mut self) -> AgentResult<usize> {
        if !self.dir.exists() {
            return Ok(0);
        }

        let mut loaded = 0;
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            let id = SessionId::new(decode_file_name(stem));
            let session = Session::load(&path, id.clone())?;
            self.sessions.insert(id, session);
            loaded += 1;
        }
        Ok(loaded)
    }

    fn path_for(&self, id: &SessionId) -> PathBuf {
        self.dir
            .join(format!("{}.jsonl", encode_file_name(id.as_str())))
    }
}

fn encode_file_name(id: &str) -> String {
    id.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn decode_file_name(name: &str) -> String {
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("pg-agent-store-{unique}"))
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_dir();
        let mut store = SessionStore::new(&dir);
        let id = store.create().header.id.clone();
        if let Some(session) = store.get_mut(&id) {
            session.append(crate::SessionEvent::User {
                text: "hello".into(),
            });
        }

        store.save(&id).unwrap();
        let mut loaded = SessionStore::new(&dir);
        loaded.load(&id).unwrap();

        assert_eq!(loaded.get(&id).unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encode_file_name_keeps_safe_chars() {
        assert_eq!(encode_file_name("session/one:2"), "session_one_2");
    }
}

#[test]
fn saved_history_can_be_resumed_and_replaced() {
    use crate::{Session, SessionEvent, SessionId, SessionStore};
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path());
    let mut first = Session::new(SessionId::generate());
    first.append(SessionEvent::User {
        text: "first".into(),
    });
    store.persist(&first).unwrap();
    let second = Session::new(SessionId::generate());
    store.persist(&second).unwrap();
    let reopened = SessionStore::new(dir.path());
    assert_eq!(reopened.recent_ids().unwrap().len(), 2);
    let mut resumed = reopened.read(first.id()).unwrap();
    assert_eq!(resumed, first);
    resumed.append(SessionEvent::Assistant {
        text: "second".into(),
    });
    reopened.persist(&resumed).unwrap();
    assert_eq!(store.read(first.id()).unwrap(), resumed);
    assert_eq!(store.read(second.id()).unwrap(), second);
}
