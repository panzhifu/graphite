//! Persistent company document canvas and workspace paths used by company
//! tools. Documents stay in the application data directory and never touch a
//! development repository.

use std::path::{Path, PathBuf};

use graphite_company_model::{
    CanvasRef, CompanyContent, DocumentNode, SKILL_DOCUMENT_VERSION, SkillDocument, SkillResource,
};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{
    Action, ActorId, AttrValue, Attributes, Command, CommandEngine, Decision, Document, DocumentId,
    EventId, NodeId, Policy, Principal, PrincipalKind, ReadSet, ResolvedCommand, Transaction,
    TransactionId, Transform2D,
};
use pg_storage::CanvasFile;

use super::document_adapter::{DocumentWorkbenchService, default_document_transform, is_document};

fn document_actor() -> ActorId {
    ActorId::from_u128(1)
}

/// Paths and persistent document canvas for company tools.
#[derive(Clone, Debug, Default)]
pub struct CompanyWorkspace {
    pub config_root: PathBuf,
}

impl CompanyWorkspace {
    pub fn new(config_root: impl Into<PathBuf>) -> Self {
        Self {
            config_root: config_root.into(),
        }
    }

    pub fn data_dir(&self) -> AppResult<PathBuf> {
        if self.config_root.as_os_str().is_empty() {
            return Err(AppError::new(
                ErrorCode::StorageIoError,
                "company workspace is unavailable",
            ));
        }
        Ok(self.config_root.join("agent-company"))
    }

    pub fn database_path(&self) -> AppResult<PathBuf> {
        Ok(self.data_dir()?.join("agent_company.db"))
    }

    pub fn documents_path(&self) -> AppResult<PathBuf> {
        Ok(self.data_dir()?.join("company_documents.graphite"))
    }

    pub fn skills_path(&self) -> AppResult<PathBuf> {
        Ok(self.data_dir()?.join("company_skills.graphite"))
    }

    pub fn tasks_path(&self) -> AppResult<PathBuf> {
        Ok(self.data_dir()?.join("company_tasks.graphite"))
    }

    pub fn open_documents(&self) -> AppResult<CompanyDocuments> {
        self.open_canvas(self.documents_path()?, "company-documents")
    }

    pub fn open_skills(&self) -> AppResult<CompanyDocuments> {
        self.open_canvas(self.skills_path()?, "company-skills")
    }

    fn open_canvas(&self, path: PathBuf, role: &str) -> AppResult<CompanyDocuments> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                AppError::new(ErrorCode::StorageIoError, "无法创建公司文档目录").with_source(error)
            })?;
        }
        let (document, file) = if path.exists() {
            CanvasFile::open(&path)?
        } else {
            let document = new_company_document(role);
            let file = CanvasFile::save_as(&path, &document)?;
            (document, file)
        };
        Ok(CompanyDocuments {
            engine: CommandEngine::new(document),
            file,
            actor: document_actor(),
        })
    }
}

fn new_company_document(role: &str) -> Document {
    let actor = document_actor();
    let mut document = Document::new(DocumentId::new());
    document.set_local_actor(actor);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str(role.into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: role.into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![
            Action::Read,
            Action::Write,
            Action::Create,
            Action::Delete,
            Action::Traverse,
        ],
    });
    document
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanySkillSummary {
    pub skill_id: String,
    pub description: String,
    pub version: String,
    pub enabled: bool,
    pub source_kind: String,
    pub source_uri: String,
    pub source_ref: String,
    pub checksum: String,
    pub locally_modified: bool,
    pub global: bool,
    pub always_load: bool,
    pub installed_at: i64,
    pub updated_at: i64,
    pub resources: Vec<SkillResource>,
    pub resource_count: usize,
}

#[derive(Debug, Clone)]
pub struct SkillDraft {
    pub skill_id: String,
    pub title: String,
    pub description: String,
    pub version: String,
    pub markdown: String,
    pub enabled: bool,
    pub source_kind: String,
    pub source_uri: String,
    pub source_ref: String,
    pub checksum: String,
    pub locally_modified: bool,
    pub global: bool,
    pub always_load: bool,
    pub resources: Vec<SkillResource>,
    pub installed_at: i64,
    pub updated_at: i64,
}

impl SkillDraft {
    pub fn local(
        skill_id: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        markdown: impl Into<String>,
    ) -> Self {
        Self {
            skill_id: skill_id.into(),
            title: title.into(),
            description: description.into(),
            version: String::new(),
            markdown: markdown.into(),
            enabled: true,
            source_kind: "local".into(),
            source_uri: String::new(),
            source_ref: String::new(),
            checksum: String::new(),
            locally_modified: false,
            global: false,
            always_load: false,
            resources: Vec::new(),
            installed_at: 0,
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompanyDocument {
    pub document_id: NodeId,
    pub canvas_id: DocumentId,
    pub title: String,
    pub markdown: String,
    pub version: u64,
    pub skill: Option<CompanySkillSummary>,
}

impl CompanyDocument {
    pub fn is_skill(&self) -> bool {
        self.skill.is_some()
    }
}

impl CompanyDocument {
    pub fn reference(&self) -> CanvasRef {
        CanvasRef {
            canvas_id: self.canvas_id,
            node_id: self.document_id,
        }
    }
}

pub struct CompanyDocuments {
    pub engine: CommandEngine,
    pub file: CanvasFile,
    pub actor: ActorId,
}

impl CompanyDocuments {
    pub fn list(&self) -> AppResult<Vec<CompanyDocument>> {
        let mut documents = Vec::new();
        for (key, node) in self.engine.document().nodes().iter() {
            if !is_document(node) {
                continue;
            }
            let id = NodeId::from_u128(*key);
            documents.push(self.read(id)?);
        }
        documents.sort_by(|a, b| {
            a.title
                .cmp(&b.title)
                .then(a.document_id.cmp(&b.document_id))
        });
        Ok(documents)
    }

    pub fn read(&self, document_id: NodeId) -> AppResult<CompanyDocument> {
        let reference = self.reference(document_id)?;
        let node = self
            .engine
            .document()
            .nodes()
            .get(document_id)
            .ok_or_else(|| AppError::new(ErrorCode::UnknownNode, "company document not found"))?;
        let content = CompanyContent::read(node).ok();
        let fallback_title = content
            .as_ref()
            .map(|value| value.title().to_owned())
            .unwrap_or_else(|| "未命名文档".to_owned());
        let skill = match &content {
            Some(CompanyContent::Skill(skill)) => Some(CompanySkillSummary {
                skill_id: skill.skill_id.clone(),
                description: skill.description.clone(),
                version: skill.version.clone(),
                enabled: skill.enabled,
                source_kind: skill.source_kind.clone(),
                source_uri: skill.source_uri.clone(),
                source_ref: skill.source_ref.clone(),
                checksum: skill.checksum.clone(),
                locally_modified: skill.locally_modified,
                global: skill.global,
                always_load: skill.always_load,
                installed_at: skill.installed_at,
                updated_at: skill.updated_at,
                resources: skill.resources.clone(),
                resource_count: skill.resources.len(),
            }),
            _ => None,
        };
        let markdown = DocumentWorkbenchService::export_markdown(&self.engine, reference)?;
        let parsed = graphite_company_model::parse_markdown(&markdown)?;
        let title = graphite_company_model::document_title(&parsed)
            .map(str::to_owned)
            .unwrap_or(fallback_title);
        Ok(CompanyDocument {
            document_id,
            canvas_id: self.engine.document().id,
            title,
            markdown,
            version: self.engine.version_of(document_id),
            skill,
        })
    }

    pub fn put_asset(&mut self, mime: &str, bytes: &[u8]) -> pg_model::AssetRef {
        self.engine.put_asset(mime, bytes)
    }

    pub fn create_skill(&mut self, draft: SkillDraft) -> AppResult<CompanyDocument> {
        let skill = build_skill_document(draft)?;
        let content = CompanyContent::Skill(Box::new(skill))
            .content()
            .map_err(|_| {
                AppError::new(ErrorCode::InvalidArgument, "invalid company skill content")
            })?;
        let count = self.engine.document().nodes().iter().count();
        let x = (count % 4) as f64 * 360.0;
        let y = (count / 4) as f64 * 220.0;
        let transform: Transform2D = default_document_transform();
        let transform = Transform2D::at(
            x,
            y,
            transform.size.width.to_f64(),
            transform.size.height.to_f64(),
        );
        let node_id = NodeId::new();
        submit_payloads(
            &mut self.engine,
            self.actor,
            vec![],
            vec![
                ResolvedCommand::AddNode {
                    id: node_id,
                    kind: graphite_company_model::TEXT_CARD,
                    parent: None,
                    position: 0,
                    transform,
                },
                ResolvedCommand::SetNodeContent {
                    id: node_id,
                    content,
                    expected_version: 0,
                },
            ],
        )?;
        self.save()?;
        self.read(node_id)
    }

    pub fn replace_skill(
        &mut self,
        document_id: NodeId,
        draft: SkillDraft,
    ) -> AppResult<CompanyDocument> {
        let node = self
            .engine
            .document()
            .nodes()
            .get(document_id)
            .ok_or_else(|| AppError::new(ErrorCode::UnknownNode, "company skill not found"))?;
        let existing = match CompanyContent::read(node) {
            Ok(CompanyContent::Skill(skill)) => *skill,
            _ => {
                return Err(AppError::new(
                    ErrorCode::InvalidArgument,
                    "node is not a company skill",
                ));
            }
        };
        let mut skill = build_skill_document(draft)?;
        if skill.installed_at == 0 {
            skill.installed_at = existing.installed_at;
        }
        let content = CompanyContent::Skill(Box::new(skill))
            .content()
            .map_err(|_| {
                AppError::new(ErrorCode::InvalidArgument, "invalid company skill content")
            })?;
        let expected = self.engine.version_of(document_id);
        submit_payloads(
            &mut self.engine,
            self.actor,
            vec![ReadSet::Node {
                id: document_id,
                version: expected,
            }],
            vec![ResolvedCommand::SetNodeContent {
                id: document_id,
                content,
                expected_version: expected,
            }],
        )?;
        self.save()?;
        self.read(document_id)
    }

    pub fn set_skill_enabled(
        &mut self,
        document_id: NodeId,
        enabled: bool,
    ) -> AppResult<CompanyDocument> {
        self.update_skill(document_id, |skill| skill.enabled = enabled)
    }

    pub fn set_skill_global(
        &mut self,
        document_id: NodeId,
        global: bool,
    ) -> AppResult<CompanyDocument> {
        self.update_skill(document_id, |skill| skill.global = global)
    }

    pub fn set_skill_always_load(
        &mut self,
        document_id: NodeId,
        always_load: bool,
    ) -> AppResult<CompanyDocument> {
        self.update_skill(document_id, |skill| skill.always_load = always_load)
    }

    fn update_skill(
        &mut self,
        document_id: NodeId,
        mutate: impl FnOnce(&mut SkillDocument),
    ) -> AppResult<CompanyDocument> {
        let node = self
            .engine
            .document()
            .nodes()
            .get(document_id)
            .ok_or_else(|| AppError::new(ErrorCode::UnknownNode, "company skill not found"))?;
        let CompanyContent::Skill(skill) = CompanyContent::read(node).map_err(|_| {
            AppError::new(ErrorCode::InvalidArgument, "node is not a company skill")
        })?
        else {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "node is not a company skill",
            ));
        };
        let mut skill = *skill;
        mutate(&mut skill);
        let content = CompanyContent::Skill(Box::new(skill))
            .content()
            .map_err(|_| {
                AppError::new(ErrorCode::InvalidArgument, "invalid company skill content")
            })?;
        let expected = self.engine.version_of(document_id);
        submit_payloads(
            &mut self.engine,
            self.actor,
            vec![ReadSet::Node {
                id: document_id,
                version: expected,
            }],
            vec![ResolvedCommand::SetNodeContent {
                id: document_id,
                content,
                expected_version: expected,
            }],
        )?;
        self.save()?;
        self.read(document_id)
    }

    pub fn create(&mut self, title: Option<&str>, markdown: &str) -> AppResult<CompanyDocument> {
        let mut markdown = markdown.to_owned();
        let parsed = graphite_company_model::parse_markdown(&markdown)?;
        if parsed.title().is_none()
            && let Some(title) = title.map(str::trim).filter(|title| !title.is_empty())
        {
            markdown = format!("# {title}\n\n{markdown}");
        }
        let count = self
            .engine
            .document()
            .nodes()
            .iter()
            .filter(|(_, node)| is_document(node))
            .count();
        let x = (count % 4) as f64 * 360.0;
        let y = (count / 4) as f64 * 220.0;
        let transform: Transform2D = default_document_transform();
        let transform = Transform2D::at(
            x,
            y,
            transform.size.width.to_f64(),
            transform.size.height.to_f64(),
        );
        let node_id = NodeId::new();
        let reference = CanvasRef {
            canvas_id: self.engine.document().id,
            node_id,
        };
        DocumentWorkbenchService::import_markdown(
            &mut self.engine,
            reference,
            &markdown,
            self.actor,
            None,
            transform,
        )?;
        self.save()?;
        self.read(node_id)
    }

    pub fn update(
        &mut self,
        document_id: NodeId,
        markdown: &str,
        expected_version: Option<u64>,
    ) -> AppResult<CompanyDocument> {
        let reference = self.reference(document_id)?;
        if let Some(expected) = expected_version
            && self.engine.version_of(document_id) != expected
        {
            return Err(AppError::new(
                ErrorCode::StaleData,
                "document version does not match expected_version",
            )
            .with_field("document_id", document_id.to_string())
            .with_field("expected_version", expected.to_string())
            .with_field(
                "actual_version",
                self.engine.version_of(document_id).to_string(),
            ));
        }
        let transform = default_document_transform();
        let current_version = self.engine.version_of(document_id);
        DocumentWorkbenchService::import_markdown(
            &mut self.engine,
            reference,
            markdown,
            self.actor,
            Some(current_version),
            transform,
        )?;
        self.save()?;
        self.read(document_id)
    }

    pub fn delete(&mut self, document_id: NodeId) -> AppResult<CanvasRef> {
        let reference = self.reference(document_id)?;
        let transaction = TransactionId::new();
        let command = Command::new(
            EventId::new(),
            transaction,
            self.actor,
            self.engine.revision_for(self.actor),
            vec![ReadSet::Node {
                id: document_id,
                version: self.engine.version_of(document_id),
            }],
            ResolvedCommand::RemoveNode { id: document_id },
        );
        self.engine
            .submit(Transaction::new(transaction, self.actor, vec![command]))?;
        self.save()?;
        Ok(reference)
    }

    pub fn references_for(&self, document_ids: &[NodeId]) -> AppResult<Vec<CanvasRef>> {
        let mut references = Vec::with_capacity(document_ids.len());
        for id in document_ids {
            references.push(self.reference(*id)?);
        }
        Ok(references)
    }

    pub fn reference(&self, document_id: NodeId) -> AppResult<CanvasRef> {
        let Some(node) = self.engine.document().nodes().get(document_id) else {
            return Err(
                AppError::new(ErrorCode::UnknownNode, "company document not found")
                    .with_field("document_id", document_id.to_string()),
            );
        };
        if !is_document(node) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "node is not a company document",
            )
            .with_field("document_id", document_id.to_string()));
        }
        Ok(CanvasRef {
            canvas_id: self.engine.document().id,
            node_id: document_id,
        })
    }

    fn save(&mut self) -> AppResult<()> {
        self.file.save(self.engine.document())
    }
}

fn build_skill_document(draft: SkillDraft) -> AppResult<SkillDocument> {
    let mut markdown = draft.markdown;
    let parsed = graphite_company_model::parse_markdown(&markdown)?;
    if parsed.title().is_none() && !draft.title.trim().is_empty() {
        markdown = format!("# {}\n\n{markdown}", draft.title.trim());
    }
    let doc = graphite_company_model::parse_markdown(&markdown)?;
    let title = graphite_company_model::document_title(&doc)
        .unwrap_or(draft.title.trim())
        .to_owned();
    let mut document = DocumentNode::new(title);
    document.body = doc;
    Ok(SkillDocument {
        schema_version: SKILL_DOCUMENT_VERSION,
        skill_id: draft.skill_id,
        description: draft.description,
        version: draft.version,
        document,
        enabled: draft.enabled,
        source_kind: draft.source_kind,
        source_uri: draft.source_uri,
        source_ref: draft.source_ref,
        checksum: draft.checksum,
        locally_modified: draft.locally_modified,
        global: draft.global,
        always_load: draft.always_load,
        resources: draft.resources,
        installed_at: draft.installed_at,
        updated_at: draft.updated_at,
    })
}

fn submit_payloads(
    engine: &mut CommandEngine,
    actor: ActorId,
    reads: Vec<ReadSet>,
    payloads: Vec<ResolvedCommand>,
) -> AppResult<()> {
    let transaction = TransactionId::new();
    let commands = payloads
        .into_iter()
        .map(|payload| {
            Command::new(
                EventId::new(),
                transaction,
                actor,
                engine.revision_for(actor),
                reads.clone(),
                payload,
            )
        })
        .collect();
    engine
        .submit(Transaction::new(transaction, actor, commands))
        .map_err(AppError::from)?;
    Ok(())
}

/// Parse a document id from tool arguments or a task reference.
pub fn parse_document_id(value: &str) -> AppResult<NodeId> {
    NodeId::parse(value.trim()).map_err(|_| {
        AppError::new(
            ErrorCode::InvalidArgument,
            format!("invalid document id: {value}"),
        )
    })
}

/// Path existence helper for diagnostics/tests.
pub fn documents_path(root: &Path) -> AppResult<PathBuf> {
    CompanyWorkspace::new(root).documents_path()
}
