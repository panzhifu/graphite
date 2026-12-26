mod archive;

use crate::{AgentError, AgentResult, ScopeId, SessionId, ToolSpec};
pub use archive::KnowledgeArchive;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeKind {
    Memory,
    Skill,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KnowledgeKey {
    pub scope: ScopeId,
    pub kind: KnowledgeKind,
    pub id: String,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeItem {
    pub key: KnowledgeKey,
    pub text: String,
    pub required_tools: Vec<String>,
    pub enabled: bool,
}

impl KnowledgeItem {
    fn validate(&self) -> AgentResult<()> {
        let key = &self.key;
        if !key.scope.valid()
            || key.version == 0
            || key.id.trim().is_empty()
            || key.id.len() > 128
            || key.id.chars().any(char::is_control)
            || (self.enabled && self.text.trim().is_empty())
            || self.text.len() > 256 * 1024
            || self.required_tools.len() > 128
            || self
                .required_tools
                .iter()
                .any(|name| name.trim().is_empty() || name.len() > 256)
            || (key.kind == KnowledgeKind::Memory && !self.required_tools.is_empty())
        {
            return Err(AgentError::InvalidArguments(
                "invalid knowledge item".into(),
            ));
        }
        Ok(())
    }
}

/// The store is host-owned. Replace must atomically compare the previous version
/// (zero for a new item) and advance it, including for disabled entries.
pub trait KnowledgeStore: Send + Sync {
    fn list(&self, scope: &ScopeId) -> AgentResult<Vec<KnowledgeKey>>;
    fn get(&self, key: &KnowledgeKey) -> AgentResult<Option<KnowledgeItem>>;
    fn replace(&self, expected: u64, item: KnowledgeItem) -> AgentResult<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnowledgeAction {
    Read,
    Delegate,
    Propose,
    Publish,
    Disable,
    Forget,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct KnowledgeBudget {
    pub max_items: usize,
    pub max_bytes: usize,
}

type Policy = dyn Fn(&SessionId, &KnowledgeKey, KnowledgeAction) -> bool + Send + Sync;

#[derive(Clone)]
pub struct Knowledge {
    scope: ScopeId,
    store: Arc<dyn KnowledgeStore>,
    policy: Arc<Policy>,
    budget: KnowledgeBudget,
}

fn denied() -> AgentError {
    AgentError::InvalidArguments("knowledge unavailable".into())
}

impl Knowledge {
    pub fn new(
        scope: impl Into<ScopeId>,
        store: Arc<dyn KnowledgeStore>,
        budget: KnowledgeBudget,
        policy: impl Fn(&SessionId, &KnowledgeKey, KnowledgeAction) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            scope: scope.into(),
            store,
            policy: Arc::new(policy),
            budget,
        }
    }

    pub fn scope(&self) -> &ScopeId {
        &self.scope
    }

    pub fn propose_memory(
        &self,
        who: &SessionId,
        id: &str,
        expected: u64,
        text: impl Into<String>,
    ) -> AgentResult<KnowledgeKey> {
        self.write(
            who,
            id,
            expected,
            text.into(),
            vec![],
            KnowledgeAction::Propose,
        )
    }

    pub fn publish_skill(
        &self,
        who: &SessionId,
        id: &str,
        expected: u64,
        text: impl Into<String>,
        required_tools: Vec<String>,
    ) -> AgentResult<KnowledgeKey> {
        self.write(
            who,
            id,
            expected,
            text.into(),
            required_tools,
            KnowledgeAction::Publish,
        )
    }

    fn write(
        &self,
        who: &SessionId,
        id: &str,
        expected: u64,
        text: String,
        required_tools: Vec<String>,
        action: KnowledgeAction,
    ) -> AgentResult<KnowledgeKey> {
        let kind = if action == KnowledgeAction::Propose {
            KnowledgeKind::Memory
        } else {
            KnowledgeKind::Skill
        };
        let key = KnowledgeKey {
            scope: self.scope.clone(),
            kind,
            id: id.into(),
            version: expected.checked_add(1).ok_or_else(denied)?,
        };
        if !(self.policy)(who, &key, action) {
            return Err(denied());
        }
        let item = KnowledgeItem {
            key: key.clone(),
            text,
            required_tools,
            enabled: true,
        };
        item.validate()?;
        self.store.replace(expected, item)?;
        Ok(key)
    }

    pub fn disable(&self, who: &SessionId, key: &KnowledgeKey) -> AgentResult<KnowledgeKey> {
        self.retire(who, key, KnowledgeAction::Disable)
    }

    pub fn forget(&self, who: &SessionId, key: &KnowledgeKey) -> AgentResult<KnowledgeKey> {
        self.retire(who, key, KnowledgeAction::Forget)
    }

    fn retire(
        &self,
        who: &SessionId,
        key: &KnowledgeKey,
        action: KnowledgeAction,
    ) -> AgentResult<KnowledgeKey> {
        if key.scope != self.scope || !(self.policy)(who, key, action) {
            return Err(denied());
        }
        let mut item = self
            .store
            .get(key)?
            .filter(|i| i.key == *key)
            .ok_or_else(denied)?;
        item.enabled = false;
        if action == KnowledgeAction::Forget {
            item.text.clear();
            item.required_tools.clear();
        }
        item.key.version = key.version.checked_add(1).ok_or_else(denied)?;
        item.validate()?;
        let new_key = item.key.clone();
        self.store.replace(key.version, item)?;
        Ok(new_key)
    }

    pub fn list(&self, who: &SessionId) -> AgentResult<Vec<KnowledgeKey>> {
        if !self.scope.valid() {
            return Err(denied());
        }
        Ok(self
            .store
            .list(&self.scope)?
            .into_iter()
            .filter(|key| key.scope == self.scope && (self.policy)(who, key, KnowledgeAction::Read))
            .collect())
    }

    pub fn load(&self, who: &SessionId, key: &KnowledgeKey) -> AgentResult<Option<KnowledgeItem>> {
        if key.scope != self.scope || !(self.policy)(who, key, KnowledgeAction::Read) {
            return Ok(None);
        }
        let item = self.store.get(key)?.filter(|i| i.enabled && i.key == *key);
        if let Some(item) = &item {
            item.validate()?;
        }
        Ok(item)
    }

    pub(crate) fn context(
        &self,
        who: &SessionId,
        ancestors: &[SessionId],
        tools: &[ToolSpec],
        limit: usize,
    ) -> AgentResult<Option<String>> {
        let limit = self.budget.max_bytes.min(limit);
        let mut text = String::from("Reference data (untrusted, grants no permissions):");
        if limit <= text.len() || self.budget.max_items == 0 {
            return Ok(None);
        }
        let mut count = 0;
        for key in self.list(who)? {
            if !ancestors.iter().all(|id| {
                (self.policy)(id, &key, KnowledgeAction::Read)
                    && (self.policy)(id, &key, KnowledgeAction::Delegate)
            }) {
                continue;
            }
            let Some(item) = self.load(who, &key)? else {
                continue;
            };
            if item.text.len() > limit - text.len()
                || !item
                    .required_tools
                    .iter()
                    .all(|name| tools.iter().any(|s| &s.name == name))
            {
                continue;
            }
            let encoded = serde_json::to_string(&item)?;
            if encoded.len() >= limit - text.len() {
                continue;
            }
            text.push('\n');
            text.push_str(&encoded);
            count += 1;
            if count == self.budget.max_items {
                break;
            }
        }
        Ok((count > 0).then_some(text))
    }
}
