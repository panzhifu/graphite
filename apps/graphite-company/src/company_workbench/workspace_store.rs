//! Persistent company document canvas and workspace paths used by company
//! tools. Documents stay in the application data directory and never touch a
//! development repository.

use std::path::{Path, PathBuf};

use graphite_company_model::CanvasRef;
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

    pub fn tasks_path(&self) -> AppResult<PathBuf> {
        Ok(self.data_dir()?.join("company_tasks.graphite"))
    }

    pub fn open_documents(&self) -> AppResult<CompanyDocuments> {
        let path = self.documents_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                AppError::new(ErrorCode::StorageIoError, "无法创建公司文档目录").with_source(error)
            })?;
        }
        let (document, file) = if path.exists() {
            CanvasFile::open(&path)?
        } else {
            let document = new_company_document();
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

fn new_company_document() -> Document {
    let actor = document_actor();
    let mut document = Document::new(DocumentId::new());
    document.set_local_actor(actor);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str("company-documents".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "company-documents".into(),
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

#[derive(Debug, Clone)]
pub struct CompanyDocument {
    pub document_id: NodeId,
    pub canvas_id: DocumentId,
    pub title: String,
    pub markdown: String,
    pub version: u64,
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
        let markdown = DocumentWorkbenchService::export_markdown(&self.engine, reference)?;
        let parsed = graphite_company_model::parse_markdown(&markdown)?;
        let title = graphite_company_model::document_title(&parsed)
            .unwrap_or("未命名文档")
            .to_owned();
        Ok(CompanyDocument {
            document_id,
            canvas_id: self.engine.document().id,
            title,
            markdown,
            version: self.engine.version_of(document_id),
        })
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
