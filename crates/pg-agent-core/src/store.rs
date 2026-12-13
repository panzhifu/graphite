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
        fs::create_dir_all(&self.dir)?;
        session.save(&self.path_for(id))?;
        Ok(())
    }

    pub fn save_all(&self) -> AgentResult<()> {
        fs::create_dir_all(&self.dir)?;
        for id in self.sessions.keys() {
            self.save(id)?;
        }
        Ok(())
    }

    pub fn load(&mut self, id: &SessionId) -> AgentResult<()> {
        let path = self.path_for(id);
        let session = Session::load(&path, id.clone())?;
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
