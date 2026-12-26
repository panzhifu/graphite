use super::store::{list_keys, load_items, replace_item, write_items};
use super::{KnowledgeItem, KnowledgeKey, KnowledgeStore, denied};
use crate::{AgentResult, ScopeId};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// Durable JSON-backed knowledge store with write-through atomic snapshots.
///
/// Every successful `replace` is persisted before it becomes visible in
/// memory, so reopening the same path restores the exact latest version.
pub struct KnowledgeFileStore {
    path: PathBuf,
    items: Mutex<Vec<KnowledgeItem>>,
}

impl KnowledgeFileStore {
    pub fn open(path: impl Into<PathBuf>) -> AgentResult<Self> {
        let path = path.into();
        if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let items = if path.exists() {
            load_items(&path)?
        } else {
            Vec::new()
        };
        Ok(Self {
            path,
            items: Mutex::new(items),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> AgentResult<MutexGuard<'_, Vec<KnowledgeItem>>> {
        self.items.lock().map_err(|_| denied())
    }
}

impl KnowledgeStore for KnowledgeFileStore {
    fn list(&self, scope: &ScopeId) -> AgentResult<Vec<KnowledgeKey>> {
        Ok(list_keys(&self.lock()?, scope))
    }

    fn get(&self, key: &KnowledgeKey) -> AgentResult<Option<KnowledgeItem>> {
        Ok(self.lock()?.iter().find(|item| item.key == *key).cloned())
    }

    fn replace(&self, expected: u64, item: KnowledgeItem) -> AgentResult<()> {
        let mut items = self.lock()?;
        let mut next = items.clone();
        replace_item(&mut next, expected, item)?;
        write_items(&self.path, &next)?;
        *items = next;
        Ok(())
    }
}
