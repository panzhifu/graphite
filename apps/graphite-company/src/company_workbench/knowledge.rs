//! Bridges the company employee memory store (`pg-employee` employee node
//! memories) into `pg-agent-core::Knowledge` so verified memories are injected
//! into employee conversations.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use graphite_company_model::{EmployeeId, MemoryStatus};
use pg_agent_core::{
    AgentError, AgentResult, Knowledge, KnowledgeAction, KnowledgeBudget, KnowledgeItem,
    KnowledgeKey, KnowledgeKind, KnowledgeStore, ScopeId,
};
use pg_employee::directory::compat::DirectoryCompany;

const MAX_ITEMS: usize = 8;
const MAX_BYTES: usize = 4_000;

/// Scope shared by one employee's long-term memories.
pub fn employee_scope(employee_id: &str) -> ScopeId {
    ScopeId::new(format!("employee:{employee_id}"))
}

/// Read-only `KnowledgeStore` over one employee's verified, active memories.
pub struct EmployeeKnowledgeStore {
    config_root: PathBuf,
    employee_id: String,
    cache: RwLock<Option<HashMap<KnowledgeKey, KnowledgeItem>>>,
}

impl EmployeeKnowledgeStore {
    pub fn new(config_root: impl Into<PathBuf>, employee_id: impl Into<String>) -> Self {
        Self {
            config_root: config_root.into(),
            employee_id: employee_id.into(),
            cache: RwLock::new(None),
        }
    }

    fn scope(&self) -> ScopeId {
        employee_scope(&self.employee_id)
    }

    fn load_eligible(&self) -> AgentResult<HashMap<KnowledgeKey, KnowledgeItem>> {
        let company =
            DirectoryCompany::open_at(&self.config_root).map_err(AgentError::InvalidEvent)?;
        let snapshot = company
            .directory()
            .snapshot()
            .map_err(|error| AgentError::InvalidEvent(error.to_string()))?;
        let id = EmployeeId::parse(&self.employee_id)
            .map_err(|error| AgentError::InvalidEvent(error.to_string()))?;
        let node = snapshot
            .employee(&id)
            .ok_or_else(|| AgentError::InvalidEvent("employee not found in overview".into()))?;
        let archived: std::collections::HashSet<&str> = snapshot
            .meta
            .archived_projects
            .iter()
            .map(|project| project.project.as_str())
            .collect();
        let mut memories: Vec<_> = node
            .memories
            .iter()
            .filter(|memory| {
                memory.status == MemoryStatus::Verified
                    && memory.superseded_at.is_none()
                    && !archived.contains(memory.project.as_str())
            })
            .collect();
        memories.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        let scope = self.scope();
        let mut items = HashMap::new();
        for memory in memories {
            let version = u64::try_from(memory.id).unwrap_or(1).max(1);
            let key = KnowledgeKey {
                scope: scope.clone(),
                kind: KnowledgeKind::Memory,
                id: format!("memory-{}", memory.id),
                version,
            };
            let text = format!(
                "[项目 {} / 模块 {} / 记忆 #{}]\n{}\n凭证：{}",
                memory.project, memory.module, memory.id, memory.summary, memory.evidence
            );
            items.insert(
                key.clone(),
                KnowledgeItem {
                    key,
                    text,
                    required_tools: Vec::new(),
                    enabled: true,
                },
            );
        }
        Ok(items)
    }

    fn refresh(&self) -> AgentResult<HashMap<KnowledgeKey, KnowledgeItem>> {
        let items = self.load_eligible()?;
        if let Ok(mut cache) = self.cache.write() {
            *cache = Some(items.clone());
        }
        Ok(items)
    }
}

impl KnowledgeStore for EmployeeKnowledgeStore {
    fn list(&self, scope: &ScopeId) -> AgentResult<Vec<KnowledgeKey>> {
        if scope != &self.scope() {
            return Ok(Vec::new());
        }
        let items = self.refresh()?;
        Ok(items.into_keys().collect())
    }

    fn get(&self, key: &KnowledgeKey) -> AgentResult<Option<KnowledgeItem>> {
        if key.scope != self.scope() || key.kind != KnowledgeKind::Memory {
            return Ok(None);
        }
        if let Ok(cache) = self.cache.read()
            && let Some(items) = cache.as_ref()
            && let Some(item) = items.get(key)
        {
            return Ok(Some(item.clone()));
        }
        let items = self.refresh()?;
        Ok(items.get(key).cloned())
    }

    fn replace(&self, _expected: u64, _item: KnowledgeItem) -> AgentResult<()> {
        // Employee memories require explicit human verification (pending ->
        // verified) through the employee drawer/CLI; the agent runtime may
        // only read verified memories until a dedicated proposal tool exists.
        Err(AgentError::InvalidArguments(
            "employee knowledge is read-only during conversation".into(),
        ))
    }
}

/// Build the knowledge context attached to an employee conversation turn.
pub fn knowledge_for_employee(config_root: &Path, employee_id: &str) -> Knowledge {
    let store = Arc::new(EmployeeKnowledgeStore::new(config_root, employee_id));
    Knowledge::new(
        employee_scope(employee_id),
        store,
        KnowledgeBudget {
            max_items: MAX_ITEMS,
            max_bytes: MAX_BYTES,
        },
        |_, _, action| matches!(action, KnowledgeAction::Read),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_core::{AgentLoop, ModelAdapter, ModelRequest, ModelResponse, Session, SessionId};
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::StaffEdit;
    use std::sync::Mutex;

    struct Capture(Arc<Mutex<Vec<ModelRequest>>>);
    impl ModelAdapter for Capture {
        fn name(&self) -> &str {
            "capture"
        }
        fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
            self.0.lock().unwrap().push(request.clone());
            Ok(ModelResponse::text("ok"))
        }
        fn complete_stream(
            &self,
            request: &ModelRequest,
            _on_event: &mut dyn FnMut(pg_agent_core::ModelStreamEvent) -> AgentResult<()>,
        ) -> AgentResult<ModelResponse> {
            self.complete(request)
        }
    }

    fn setup() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        company
            .add_trial(&StaffEdit {
                name: "总智能体".into(),
                direction: "管理".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        company
            .add_trial(&StaffEdit {
                name: "员工乙".into(),
                direction: "开发".into(),
                acting: None,
                manager_id: Some("GH-0001".into()),
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        dir
    }

    #[test]
    fn only_verified_active_memories_reach_the_model_for_the_right_employee() {
        let dir = setup();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        let verified = company
            .remember("GH-0001", "graphite", "memory", "已核实结论", "证据一")
            .unwrap();
        company.verify_memory("GH-0001", verified).unwrap();
        let pending = company
            .remember("GH-0001", "graphite", "memory", "待核实结论", "证据二")
            .unwrap();
        assert!(pending > 0);
        let archived = company
            .remember("GH-0001", "旧项目", "memory", "归档项目结论", "证据三")
            .unwrap();
        company.verify_memory("GH-0001", archived).unwrap();
        company.archive_project("旧项目").unwrap();
        let other = company
            .remember("GH-0002", "graphite", "memory", "乙的私有记忆", "证据四")
            .unwrap();
        company.verify_memory("GH-0002", other).unwrap();

        let seen = Arc::new(Mutex::new(Vec::new()));
        let agent = AgentLoop::without_tools(Box::new(Capture(seen.clone())), 2)
            .with_knowledge(knowledge_for_employee(dir.path(), "GH-0001"));
        agent
            .run_turn(&mut Session::new(SessionId::new("chat-1")), "回忆一下")
            .unwrap();
        let request = seen.lock().unwrap()[0].clone();
        let injected = request
            .messages
            .iter()
            .filter_map(|message| match message {
                pg_agent_core::Message::User { text } if text.starts_with("Reference data") => {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(injected.contains("已核实结论"));
        assert!(injected.contains("证据一"));
        for forbidden in ["待核实结论", "归档项目结论", "乙的私有记忆"] {
            assert!(!injected.contains(forbidden), "leaked {forbidden}");
        }
        assert!(
            !seen.lock().unwrap()[0]
                .messages
                .iter()
                .any(|message| matches!(
                    message,
                    pg_agent_core::Message::System { text } if text.contains("已核实结论")
                ))
        );
    }

    #[test]
    fn employee_knowledge_store_is_read_only_and_scoped() {
        let dir = setup();
        let store = Arc::new(EmployeeKnowledgeStore::new(dir.path(), "GH-0001"));
        let knowledge = Knowledge::new(
            employee_scope("GH-0001"),
            store.clone(),
            KnowledgeBudget {
                max_items: MAX_ITEMS,
                max_bytes: MAX_BYTES,
            },
            |_, _, action| matches!(action, KnowledgeAction::Read),
        );
        let session = SessionId::new("s");
        assert!(knowledge.propose_memory(&session, "new", 0, "x").is_err());
        assert!(knowledge.list(&session).unwrap().is_empty());
        assert!(store.list(&employee_scope("GH-0002")).unwrap().is_empty());
        assert!(store.list(&employee_scope("GH-0001")).unwrap().is_empty());
    }
}
