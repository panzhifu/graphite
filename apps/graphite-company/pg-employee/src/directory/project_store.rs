//! Each company project lives in its own standalone company project canvas.
//!
//! Path: `<config>/agent-company/projects/<PRJ-xxxx>/project.graphite`.
//! The canvas contains a standard `ProjectNode`; future project documents can
//! be added to the same canvas without changing the company overview canvas.

use std::path::{Path, PathBuf};

use graphite_company_model::{CompanyContent, ProjectId, ProjectNode};
use pg_model::{
    Action, ActorId, Attributes, Command, CommandEngine, Decision, Document, DocumentId, EventId,
    NodeId, Policy, Principal, PrincipalKind, ReadSet, ResolvedCommand, Transaction, TransactionId,
    Transform2D,
};
use pg_storage::CanvasFile;

use super::{DirectoryError, NodeBinding};

const ACTOR: ActorId = ActorId::from_u128(1);

fn actor() -> ActorId {
    ACTOR
}

fn storage_error(context: &str, error: impl std::fmt::Display) -> DirectoryError {
    DirectoryError::Storage(format!("{context}，{error}"))
}

fn new_project_document() -> Document {
    let actor = actor();
    let mut document = Document::new(DocumentId::new());
    document.set_local_actor(actor);
    document.register_principal(Principal::new(actor, PrincipalKind::User));
    document.policies_mut().add(Policy {
        id: "company-project".into(),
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

fn submit(
    engine: &mut CommandEngine,
    reads: Vec<ReadSet>,
    payloads: Vec<ResolvedCommand>,
) -> Result<(), DirectoryError> {
    let tx = TransactionId::new();
    let actor = actor();
    let commands = payloads
        .into_iter()
        .map(|payload| {
            Command::new(
                EventId::new(),
                tx,
                actor,
                engine.revision_for(actor),
                reads.clone(),
                payload,
            )
        })
        .collect();
    engine
        .submit(Transaction::new(tx, actor, commands))
        .map_err(|error| storage_error("更新项目画布", error))
}

fn find_project_node(document: &Document) -> Result<Option<(NodeId, ProjectNode)>, DirectoryError> {
    for (key, node) in document.nodes().iter() {
        let id = NodeId::from_u128(*key);
        match CompanyContent::read(node) {
            Ok(CompanyContent::Project(project)) => return Ok(Some((id, *project))),
            Ok(_) => continue,
            Err(_) => continue,
        }
    }
    Ok(None)
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectCanvasStore {
    root: PathBuf,
}

impl ProjectCanvasStore {
    pub(crate) fn new(config_root: &Path) -> Self {
        Self {
            root: config_root.join("agent-company").join("projects"),
        }
    }

    fn project_dir(&self, id: &ProjectId) -> PathBuf {
        self.root.join(id.as_str())
    }

    fn project_path(&self, id: &ProjectId) -> PathBuf {
        self.project_dir(id).join("project.graphite")
    }

    /// Path of the project's standalone canvas (also useful to the app UI).
    pub fn canvas_path(config_root: &Path, id: &ProjectId) -> PathBuf {
        Self::new(config_root).project_path(id)
    }

    pub(crate) fn list(&self) -> Result<Vec<ProjectNode>, DirectoryError> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(storage_error("读取项目画布目录失败", error)),
        };
        let mut projects = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| storage_error("读取项目画布条目失败", error))?;
            if !entry
                .file_type()
                .map_err(|error| storage_error("读取项目画布类型失败", error))?
                .is_dir()
            {
                continue;
            }
            let id_text = entry.file_name().to_string_lossy().into_owned();
            let Ok(id) = ProjectId::parse(&id_text) else {
                continue;
            };
            let path = self.project_path(&id);
            if !path.is_file() {
                continue;
            }
            let (document, _) = CanvasFile::open(&path)
                .map_err(|error| storage_error("打开项目画布失败", error))?;
            if let Some((_, project)) = find_project_node(&document)? {
                projects.push(project);
            }
        }
        projects.sort_by(|a, b| a.project_id.cmp(&b.project_id));
        Ok(projects)
    }

    pub(crate) fn get(&self, id: &ProjectId) -> Result<ProjectNode, DirectoryError> {
        let path = self.project_path(id);
        if !path.is_file() {
            return Err(DirectoryError::NotFound(format!("找不到项目节点 {id}")));
        }
        let (document, _) =
            CanvasFile::open(&path).map_err(|error| storage_error("打开项目画布失败", error))?;
        find_project_node(&document)?
            .map(|(_, project)| project)
            .ok_or_else(|| DirectoryError::Corrupt(format!("项目画布缺少项目节点 {id}")))
    }

    pub(crate) fn insert(&self, node: ProjectNode) -> Result<NodeBinding, DirectoryError> {
        let id = node.project_id.clone();
        let path = self.project_path(&id);
        if path.is_file() {
            return Err(DirectoryError::Duplicate(format!("项目画布已存在：{id}")));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| storage_error("创建项目画布目录失败", error))?;
        }
        let mut engine = CommandEngine::new(new_project_document());
        engine.set_local_actor(actor());
        let node_id = NodeId::new();
        let content = CompanyContent::Project(Box::new(node))
            .content()
            .map_err(|error| DirectoryError::Corrupt(format!("项目节点内容无效：{error:?}")))?;
        submit(
            &mut engine,
            vec![],
            vec![
                ResolvedCommand::AddNode {
                    id: node_id,
                    kind: graphite_company_model::DISPLAY_CARD,
                    parent: None,
                    position: 0,
                    transform: Transform2D::identity(),
                },
                ResolvedCommand::SetNodeContent {
                    id: node_id,
                    content,
                    expected_version: 0,
                },
            ],
        )?;
        CanvasFile::save_as(&path, engine.document())
            .map_err(|error| storage_error("保存项目画布失败", error))?;
        Ok(NodeBinding {
            node_id,
            version: engine.version_of(node_id),
        })
    }

    pub(crate) fn update(&self, node: ProjectNode) -> Result<NodeBinding, DirectoryError> {
        let id = node.project_id.clone();
        let path = self.project_path(&id);
        if !path.is_file() {
            return Err(DirectoryError::NotFound(format!("找不到项目节点 {id}")));
        }
        let (document, mut file) =
            CanvasFile::open(&path).map_err(|error| storage_error("打开项目画布失败", error))?;
        let mut engine = CommandEngine::new(document);
        engine.set_local_actor(actor());
        let (node_id, _) = find_project_node(engine.document())?
            .ok_or_else(|| DirectoryError::Corrupt(format!("项目画布缺少项目节点 {id}")))?;
        let expected = engine.version_of(node_id);
        let content = CompanyContent::Project(Box::new(node))
            .content()
            .map_err(|error| DirectoryError::Corrupt(format!("项目节点内容无效：{error:?}")))?;
        submit(
            &mut engine,
            vec![ReadSet::Node {
                id: node_id,
                version: expected,
            }],
            vec![ResolvedCommand::SetNodeContent {
                id: node_id,
                content,
                expected_version: expected,
            }],
        )?;
        file.save(engine.document())
            .map_err(|error| storage_error("保存项目画布失败", error))?;
        Ok(NodeBinding {
            node_id,
            version: engine.version_of(node_id),
        })
    }

    pub(crate) fn delete(&self, id: &ProjectId) -> Result<(), DirectoryError> {
        let path = self.project_path(id);
        if !path.is_file() {
            return Err(DirectoryError::NotFound(format!("找不到项目节点 {id}")));
        }
        std::fs::remove_file(&path).map_err(|error| storage_error("删除项目画布失败", error))?;
        if let Some(dir) = path.parent()
            && std::fs::read_dir(dir)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false)
        {
            let _ = std::fs::remove_dir(dir);
        }
        Ok(())
    }
}
