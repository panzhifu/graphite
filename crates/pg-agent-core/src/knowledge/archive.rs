use super::{KnowledgeItem, KnowledgeKey, KnowledgeStore, denied};
use crate::{AgentError, AgentResult, ScopeId};
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// One shared in-process writer. The host chooses when and where to snapshot.
#[derive(Default)]
pub struct KnowledgeArchive(Mutex<Vec<KnowledgeItem>>);

impl KnowledgeArchive {
    fn lock(&self) -> AgentResult<MutexGuard<'_, Vec<KnowledgeItem>>> {
        self.0
            .lock()
            .map_err(|_| AgentError::InvalidEvent("knowledge store unavailable".into()))
    }

    pub fn open(path: &Path) -> AgentResult<Self> {
        let items: Vec<KnowledgeItem> = serde_json::from_reader(std::fs::File::open(path)?)?;
        let mut seen = HashSet::new();
        for item in &items {
            item.validate()?;
            if !seen.insert((&item.key.scope, item.key.kind, &item.key.id)) {
                return Err(denied());
            }
        }
        Ok(Self(Mutex::new(items)))
    }

    pub fn save(&self, path: &Path) -> AgentResult<()> {
        let dir = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let items = self.lock()?;
        serde_json::to_writer(&mut file, &*items)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }
}

impl KnowledgeStore for KnowledgeArchive {
    fn list(&self, scope: &ScopeId) -> AgentResult<Vec<KnowledgeKey>> {
        Ok(self
            .lock()?
            .iter()
            .filter(|i| i.enabled && i.key.scope == *scope)
            .map(|i| i.key.clone())
            .collect())
    }
    fn get(&self, key: &KnowledgeKey) -> AgentResult<Option<KnowledgeItem>> {
        Ok(self.lock()?.iter().find(|i| i.key == *key).cloned())
    }
    fn replace(&self, expected: u64, item: KnowledgeItem) -> AgentResult<()> {
        item.validate()?;
        let mut items = self.lock()?;
        if expected.checked_add(1) != Some(item.key.version) {
            return Err(denied());
        }
        match items.iter_mut().find(|i| {
            i.key.scope == item.key.scope && i.key.kind == item.key.kind && i.key.id == item.key.id
        }) {
            Some(current) if current.key.version == expected => *current = item,
            None if expected == 0 => items.push(item),
            _ => {
                return Err(AgentError::InvalidEvent(
                    "knowledge version conflict".into(),
                ));
            }
        }
        Ok(())
    }
}
