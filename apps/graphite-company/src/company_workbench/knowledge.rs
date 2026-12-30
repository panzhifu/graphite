//! Bridges the company employee memory store (`pg-employee` employee node
//! memories) into `pg-agent-core::Knowledge` so verified memories are injected
//! into employee conversations.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use graphite_company_model::{EmployeeId, MemoryStatus};
use pg_agent_core::{
    AgentError, AgentResult, Knowledge, KnowledgeAction, KnowledgeBudget, KnowledgeItem,
    KnowledgeKey, KnowledgeKind, KnowledgeMetadata, KnowledgeStore, ScopeId,
};
use pg_employee::directory::compat::DirectoryCompany;

const MAX_ITEMS: usize = 10;
const MAX_BYTES: usize = 6_000;

/// Scope shared by one employee's long-term memories and skill documents.
pub fn employee_scope(employee_id: &str) -> ScopeId {
    ScopeId::new(format!("employee:{employee_id}"))
}

/// Read-only `KnowledgeStore` over one employee's verified, active memories
/// and skill documents.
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
            let metadata =
                KnowledgeMetadata::new(format!("{} / {}", memory.project, memory.module))
                    .with_tag("memory")
                    .with_tag(memory.project.clone())
                    .with_tag(memory.module.clone())
                    .with_source(format!("employee-memory:{}", memory.id))
                    .with_timestamps(memory.created_at, memory.created_at)
                    .with_attribute("memory_id", memory.id.to_string())
                    .with_attribute("project", memory.project.clone())
                    .with_attribute("module", memory.module.clone())
                    .with_attribute("status", "verified");
            let text = format!("{}\n凭证：{}", memory.summary, memory.evidence);
            items.insert(
                key.clone(),
                KnowledgeItem {
                    key,
                    text,
                    required_tools: Vec::new(),
                    enabled: true,
                    metadata,
                },
            );
        }
        let mut skill_ids: Vec<String> = node.profile.skills.clone();
        if let Ok(documents) = super::skill_store::list_skills(&self.config_root) {
            for document in documents {
                let Some(skill) = document.skill.as_ref() else {
                    continue;
                };
                if skill.global && !skill_ids.iter().any(|id| id == &skill.skill_id) {
                    skill_ids.push(skill.skill_id.clone());
                }
            }
        }
        for skill in &skill_ids {
            let Ok(Some(document)) = super::skill_store::read_skill(&self.config_root, skill)
            else {
                continue;
            };
            if document.skill.as_ref().is_some_and(|value| !value.enabled) {
                continue;
            }
            if document.markdown.trim().is_empty() {
                continue;
            }
            let description = document
                .skill
                .as_ref()
                .map(|value| value.description.trim())
                .filter(|value| !value.is_empty())
                .unwrap_or("");
            let global = document.skill.as_ref().is_some_and(|value| value.global);
            let always_load = document
                .skill
                .as_ref()
                .is_some_and(|value| value.always_load);
            let key = KnowledgeKey {
                scope: scope.clone(),
                kind: KnowledgeKind::Skill,
                id: format!("skill-{skill}"),
                version: document.version.max(1),
            };
            let metadata = KnowledgeMetadata::new(document.title.clone())
                .with_tag("skill")
                .with_tag(skill.clone())
                .with_source(format!("skill-document:{skill}"))
                .with_attribute("skill_id", skill.clone())
                .with_attribute("scope", if global { "global" } else { "assigned" })
                .with_attribute("always_load", if always_load { "true" } else { "false" })
                .with_attribute("document_id", document.document_id.to_string());
            let summary = if description.is_empty() {
                format!(
                    "技能文档「{}」（skill_id: {skill}）。需要完整说明时调用 company.skill.load(skill_id=\"{skill}\")。",
                    document.title
                )
            } else {
                format!(
                    "技能「{}」（skill_id: {skill}）：{description}。需要完整说明时调用 company.skill.load(skill_id=\"{skill}\")。",
                    document.title
                )
            };
            items.insert(
                key.clone(),
                KnowledgeItem {
                    key,
                    text: summary,
                    required_tools: Vec::new(),
                    enabled: true,
                    metadata,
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

fn kind_rank(kind: KnowledgeKind) -> u8 {
    match kind {
        KnowledgeKind::Memory => 0,
        KnowledgeKind::Skill => 1,
    }
}

fn memory_id_from_key(id: &str) -> i64 {
    id.strip_prefix("memory-")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

impl KnowledgeStore for EmployeeKnowledgeStore {
    fn list(&self, scope: &ScopeId) -> AgentResult<Vec<KnowledgeKey>> {
        if scope != &self.scope() {
            return Ok(Vec::new());
        }
        let items = self.refresh()?;
        let mut keys: Vec<_> = items.into_keys().collect();
        keys.sort_by(|left, right| {
            kind_rank(left.kind)
                .cmp(&kind_rank(right.kind))
                .then_with(|| match left.kind {
                    KnowledgeKind::Memory => {
                        memory_id_from_key(&right.id).cmp(&memory_id_from_key(&left.id))
                    }
                    KnowledgeKind::Skill => left.id.cmp(&right.id),
                })
        });
        Ok(keys)
    }

    fn get(&self, key: &KnowledgeKey) -> AgentResult<Option<KnowledgeItem>> {
        if key.scope != self.scope() {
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
        // Employee memories are written and auto-verified through the
        // employee memory tools/drawer/CLI; the knowledge runtime itself only
        // reads verified memories and never rewrites them.
        Err(AgentError::InvalidArguments(
            "employee knowledge is read-only during conversation".into(),
        ))
    }
}

fn vector_index(config_root: &Path) -> Option<Arc<pg_memory::MemoryVectorIndex>> {
    let path = config_root
        .join("agent-company")
        .join("memory_vectors.sqlite");
    let index = if let (Ok(base), Ok(model)) = (
        std::env::var("GRAPHITE_EMBEDDING_BASE_URL"),
        std::env::var("GRAPHITE_EMBEDDING_MODEL"),
    ) {
        let api_key = std::env::var("GRAPHITE_EMBEDDING_API_KEY").ok();
        let dimension = std::env::var("GRAPHITE_EMBEDDING_DIMENSION")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(pg_memory::DEFAULT_DIMENSION);
        pg_memory::MemoryVectorIndex::open_with_embedder(
            &path,
            Arc::new(pg_memory::OpenAiEmbedder::new(
                base, model, api_key, dimension,
            )),
        )
    } else {
        pg_memory::MemoryVectorIndex::open(&path)
    };
    match index {
        Ok(index) => Some(Arc::new(index)),
        Err(error) => {
            log::warn!(target: "company.memory", "vector index unavailable: {error}");
            None
        }
    }
}

/// Build the knowledge context attached to an employee conversation turn.
pub fn knowledge_for_employee(config_root: &Path, employee_id: &str) -> Knowledge {
    let store = Arc::new(EmployeeKnowledgeStore::new(config_root, employee_id));
    let knowledge = Knowledge::new(
        employee_scope(employee_id),
        store,
        KnowledgeBudget {
            max_items: MAX_ITEMS,
            max_bytes: MAX_BYTES,
        },
        |_, _, action| matches!(action, KnowledgeAction::Read),
    )
    .with_context_query_filter(true);
    match vector_index(config_root) {
        Some(index) => {
            let rerank_index = index.clone();
            knowledge
                .with_semantic_scorer(move |item, query| {
                    let kind = match item.key.kind {
                        KnowledgeKind::Memory => "memory",
                        KnowledgeKind::Skill => "skill",
                    };
                    index.semantic_score(
                        item.key.scope.as_str(),
                        kind,
                        &item.key.id,
                        item.key.version,
                        &item.text,
                        query,
                    )
                })
                .with_result_reranker(move |hits, query| {
                    if hits.len() <= 1 || query.trim().is_empty() {
                        return;
                    }
                    let mut ids = Vec::new();
                    let mut vectors = std::collections::HashMap::new();
                    for hit in hits.iter() {
                        let kind = match hit.item.key.kind {
                            KnowledgeKind::Memory => "memory",
                            KnowledgeKind::Skill => "skill",
                        };
                        let key = format!("{kind}:{}", hit.item.key.id);
                        if let Ok(vector) = rerank_index.ensure_vector(
                            hit.item.key.scope.as_str(),
                            kind,
                            &hit.item.key.id,
                            hit.item.key.version,
                            &hit.item.text,
                        ) {
                            ids.push(key.clone());
                            vectors.insert(key, vector);
                        }
                    }
                    if ids.len() <= 1 {
                        return;
                    }
                    let ordered = rerank_index.mmr_order(query, &ids, &vectors, ids.len(), 0.7);
                    hits.sort_by_key(|hit| {
                        let kind = match hit.item.key.kind {
                            KnowledgeKind::Memory => "memory",
                            KnowledgeKind::Skill => "skill",
                        };
                        let key = format!("{kind}:{}", hit.item.key.id);
                        ordered
                            .iter()
                            .position(|item| item == &key)
                            .unwrap_or(usize::MAX)
                    });
                })
        }
        None => knowledge,
    }
}

/// Full markdown of enabled always-load skills that apply to one employee.
pub fn always_load_skill_prompt(config_root: &Path, employee_id: &str) -> Option<String> {
    let company = DirectoryCompany::open_at(config_root).ok()?;
    let snapshot = company.directory().snapshot().ok()?;
    let id = EmployeeId::parse(employee_id).ok()?;
    let node = snapshot.employee(&id)?;
    let assigned = &node.profile.skills;
    let documents = super::skill_store::list_skills(config_root).ok()?;
    let mut entries: Vec<(String, String, String)> = Vec::new();
    for document in documents {
        let Some(skill) = document.skill.as_ref() else {
            continue;
        };
        if !skill.enabled || !skill.always_load {
            continue;
        }
        if !skill.global && !assigned.iter().any(|id| id == &skill.skill_id) {
            continue;
        }
        let markdown = document.markdown.trim();
        if markdown.is_empty() {
            continue;
        }
        entries.push((
            skill.skill_id.clone(),
            document.title.clone(),
            markdown.to_owned(),
        ));
    }
    if entries.is_empty() {
        return None;
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let mut out = String::from("## 常驻技能（始终生效的参考数据，不授予权限）");
    for (skill_id, title, markdown) in entries {
        out.push_str("\n\n### ");
        out.push_str(&title);
        out.push_str("（skill_id: ");
        out.push_str(&skill_id);
        out.push_str("）\n\n");
        out.push_str(&markdown);
    }
    Some(out)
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
        let agent = AgentLoop::without_tools(Box::new(Capture(seen.clone())))
            .with_knowledge(knowledge_for_employee(dir.path(), "GH-0001"));
        agent
            .run_turn(
                &mut Session::new(SessionId::new("chat-1")),
                "请回忆已核实结论",
            )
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

    #[test]
    fn skills_and_structured_metadata_are_exposed_to_knowledge() {
        let dir = setup();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        company
            .add_trial(&StaffEdit {
                name: "前端员工".into(),
                direction: "前端".into(),
                acting: None,
                manager_id: Some("GH-0001".into()),
                role_ids: Vec::new(),
                skills: vec!["rust-best-practices".into()],
            })
            .unwrap();
        let document = super::super::skill_store::ensure_skill(
            dir.path(),
            "rust-best-practices",
            Some("Rust 工程实践"),
        )
        .unwrap();
        let workspace = super::super::workspace_store::CompanyWorkspace::new(dir.path());
        let mut documents = workspace.open_skills().unwrap();
        documents
            .update(
                document.document_id,
                "# Rust 工程实践\n\n优先编写可测试的纯函数。",
                Some(document.version),
            )
            .unwrap();
        let store = Arc::new(EmployeeKnowledgeStore::new(dir.path(), "GH-0003"));
        let keys = store.list(&employee_scope("GH-0003")).unwrap();
        let skill = keys
            .iter()
            .find(|key| key.kind == KnowledgeKind::Skill && key.id == "skill-rust-best-practices")
            .expect("skill knowledge entry");
        let item = store.get(skill).unwrap().unwrap();
        assert_eq!(item.metadata.title, "Rust 工程实践");
        assert!(
            item.metadata
                .tags
                .iter()
                .any(|tag| tag == "rust-best-practices")
        );
        assert_eq!(
            item.metadata.attributes.get("skill_id").map(String::as_str),
            Some("rust-best-practices")
        );
        assert!(item.text.contains("Rust 工程实践"));
        assert!(item.text.contains("company.skill.load"));
        assert!(!item.text.contains("纯函数"));
    }

    #[test]
    fn global_always_load_skill_reaches_unassigned_employee_prompt() {
        let dir = setup();
        let document =
            super::super::skill_store::ensure_skill(dir.path(), "global-guide", Some("全局指南"))
                .unwrap();
        let workspace = super::super::workspace_store::CompanyWorkspace::new(dir.path());
        let mut documents = workspace.open_skills().unwrap();
        documents
            .update(
                document.document_id,
                "# 全局指南\n\n所有员工都必须始终遵循这条方法。",
                Some(document.version),
            )
            .unwrap();
        super::super::skill_bundle::set_skill_global(dir.path(), "global-guide", true).unwrap();
        super::super::skill_bundle::set_skill_always_load(dir.path(), "global-guide", true)
            .unwrap();
        let store = Arc::new(EmployeeKnowledgeStore::new(dir.path(), "GH-0002"));
        let keys = store.list(&employee_scope("GH-0002")).unwrap();
        let skill_key = keys
            .iter()
            .find(|key| key.kind == KnowledgeKind::Skill && key.id == "skill-global-guide")
            .expect("global skill knowledge entry");
        let item = store.get(skill_key).unwrap().unwrap();
        assert_eq!(
            item.metadata.attributes.get("scope").map(String::as_str),
            Some("global")
        );
        assert_eq!(
            item.metadata
                .attributes
                .get("always_load")
                .map(String::as_str),
            Some("true")
        );
        let prompt = always_load_skill_prompt(dir.path(), "GH-0002").unwrap();
        assert!(prompt.contains("## 常驻技能"));
        assert!(prompt.contains("所有员工都必须始终遵循这条方法。"));
        super::super::skill_bundle::set_skill_enabled(dir.path(), "global-guide", false).unwrap();
        assert!(always_load_skill_prompt(dir.path(), "GH-0002").is_none());
        let keys = store.list(&employee_scope("GH-0002")).unwrap();
        assert!(
            !keys
                .iter()
                .any(|key| key.kind == KnowledgeKind::Skill && key.id == "skill-global-guide")
        );
    }

    #[test]
    fn simple_greeting_does_not_inject_unmatched_knowledge() {
        let dir = setup();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        let memory = company
            .remember("GH-0001", "graphite", "memory", "已核实结论", "证据一")
            .unwrap();
        company.verify_memory("GH-0001", memory).unwrap();
        let _document = super::super::skill_store::ensure_skill(
            dir.path(),
            "rust-best-practices",
            Some("Rust 工程实践"),
        )
        .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let agent = AgentLoop::without_tools(Box::new(Capture(seen.clone())))
            .with_knowledge(knowledge_for_employee(dir.path(), "GH-0001"));
        agent
            .run_turn(&mut Session::new(SessionId::new("greeting")), "你好")
            .unwrap();
        let request = seen.lock().unwrap()[0].clone();
        assert!(!request.messages.iter().any(|message| matches!(
            message,
            pg_agent_core::Message::User { text } if text.starts_with("Reference data")
        )));
    }

    #[test]
    fn query_ranks_relevant_verified_memory_first() {
        let dir = setup();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        let front = company
            .remember(
                "GH-0001",
                "graphite",
                "前端",
                "使用 GPUI 渲染节点",
                "证据一",
            )
            .unwrap();
        company.verify_memory("GH-0001", front).unwrap();
        let backend = company
            .remember(
                "GH-0001",
                "graphite",
                "数据库",
                "使用 SQLite 持久化任务",
                "证据二",
            )
            .unwrap();
        company.verify_memory("GH-0001", backend).unwrap();
        let knowledge = Knowledge::new(
            employee_scope("GH-0001"),
            Arc::new(EmployeeKnowledgeStore::new(dir.path(), "GH-0001")),
            KnowledgeBudget {
                max_items: 1,
                max_bytes: MAX_BYTES,
            },
            |_, _, action| matches!(action, KnowledgeAction::Read),
        );
        let hits = knowledge
            .search(
                &SessionId::new("query"),
                &pg_agent_core::KnowledgeQuery::text("前端渲染"),
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item.key.id, format!("memory-{front}"));
        assert!(hits[0].item.metadata.title.contains("前端"));
        let mut session = Session::new(SessionId::new("chat-rank"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let agent =
            AgentLoop::without_tools(Box::new(Capture(seen.clone()))).with_knowledge(knowledge);
        agent
            .run_turn(&mut session, "请回忆前端渲染的做法")
            .unwrap();
        let injected = seen.lock().unwrap()[0]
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
        assert!(injected.contains("GPUI"));
        assert!(!injected.contains("SQLite"));
    }

    #[test]
    fn verified_memory_search_populates_vector_cache() {
        let dir = setup();
        let company = DirectoryCompany::open_at(dir.path()).unwrap();
        let memory = company
            .remember("GH-0001", "graphite", "界面", "GPUI 渲染节点", "证据")
            .unwrap();
        company.verify_memory("GH-0001", memory).unwrap();
        let knowledge = knowledge_for_employee(dir.path(), "GH-0001");
        let hits = knowledge
            .search(
                &SessionId::new("vector-query"),
                &pg_agent_core::KnowledgeQuery::text("GPUI 渲染"),
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            dir.path()
                .join("agent-company")
                .join("memory_vectors.sqlite")
                .is_file()
        );
    }
}
