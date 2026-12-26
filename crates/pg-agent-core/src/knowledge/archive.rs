use super::store::{list_keys, load_items, replace_item, write_items};
use super::{KnowledgeItem, KnowledgeKey, KnowledgeStore};
use crate::{AgentError, AgentResult, ScopeId};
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
        Ok(Self(Mutex::new(load_items(path)?)))
    }

    pub fn save(&self, path: &Path) -> AgentResult<()> {
        let items = self.lock()?;
        write_items(path, &items)
    }
}

impl KnowledgeStore for KnowledgeArchive {
    fn list(&self, scope: &ScopeId) -> AgentResult<Vec<KnowledgeKey>> {
        Ok(list_keys(&self.lock()?, scope))
    }
    fn get(&self, key: &KnowledgeKey) -> AgentResult<Option<KnowledgeItem>> {
        Ok(self.lock()?.iter().find(|i| i.key == *key).cloned())
    }
    fn replace(&self, expected: u64, item: KnowledgeItem) -> AgentResult<()> {
        let mut items = self.lock()?;
        replace_item(&mut items, expected, item)
    }
}
