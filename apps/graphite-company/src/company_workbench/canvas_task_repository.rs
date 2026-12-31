//! Canvas-backed task repository.
//!
//! The task canvas (`agent-company/company_tasks.graphite`) is the single
//! source of truth for company tasks. Each task is one standard Graphite node:
//! geometry, selection, history and persistence reuse the unified node model;
//! the node content stores the serialized `Task` aggregate directly.

use std::path::{Path, PathBuf};

use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{
    Action, ActorId, Attributes, Command, CommandEngine, Decision, Document, DocumentId, EventId,
    KindId, NodeContent, NodeId, Policy, Principal, PrincipalKind, ReadSet, ResolvedCommand,
    Transaction, TransactionId, Transform2D,
};
use pg_storage::CanvasFile;

use super::ledger::{TaskRepository, conflict_error};
use super::model::TaskId;
use super::task::Task;
use super::workspace_store::CompanyWorkspace;

pub const TASK_CANVAS_KIND: KindId = KindId::from_u128(u128::from_be_bytes(*b"company/taskcard"));
const TASK_CONTENT_VERSION: u32 = 1;

fn actor() -> ActorId {
    ActorId::from_u128(1)
}

fn storage_error(context: &str, error: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::StorageIoError, format!("{context}: {error}"))
}

fn corrupt(task_id: Option<TaskId>, message: &str) -> AppError {
    let error = AppError::new(ErrorCode::ProjectCorrupted, message);
    match task_id {
        Some(id) => error.with_field("task_id", id.to_string()),
        None => error,
    }
}

fn new_task_document() -> Document {
    let actor = actor();
    let mut document = Document::new(DocumentId::new());
    document.set_local_actor(actor);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", pg_model::AttrValue::Str("company-tasks".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "company-tasks".into(),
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

fn decode_task(node: &pg_model::Node) -> AppResult<Option<Task>> {
    if node.kind != TASK_CANVAS_KIND {
        return Ok(None);
    }
    if node.content.version != TASK_CONTENT_VERSION {
        return Err(corrupt(
            None,
            &format!(
                "task node content version {} is not supported",
                node.content.version
            ),
        ));
    }
    let task: Task = serde_json::from_slice(&node.content.data)
        .map_err(|error| corrupt(None, &format!("task node content is corrupted: {error}")))?;
    Ok(Some(task))
}

fn serialize_task(task: &Task) -> AppResult<NodeContent> {
    serde_json::to_vec(task)
        .map(|data| NodeContent::new(TASK_CONTENT_VERSION, data))
        .map_err(|error| {
            AppError::new(ErrorCode::StorageIoError, "serializing task node").with_source(error)
        })
}

fn submit(
    engine: &mut CommandEngine,
    reads: Vec<ReadSet>,
    payloads: Vec<ResolvedCommand>,
) -> AppResult<()> {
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
        .map_err(|error| storage_error("updating task canvas", error))
}

fn task_transform(index: usize) -> Transform2D {
    let x = (index % 4) as f64 * 360.0;
    let y = (index / 4) as f64 * 220.0;
    Transform2D::at(x, y, 320., 180.)
}

/// Task repository backed by one standalone task canvas file.
#[derive(Clone, Debug)]
pub struct CanvasTaskRepository {
    path: PathBuf,
    event_log: Option<PathBuf>,
}

impl CanvasTaskRepository {
    pub fn open(path: impl Into<PathBuf>) -> AppResult<Self> {
        let path = path.into();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| storage_error("creating task canvas directory", error))?;
        }
        let event_log = path.parent().and_then(|parent| {
            let candidate = parent.join("agent_company.db");
            let in_company_dir = parent
                .file_name()
                .is_some_and(|name| name == "agent-company");
            (in_company_dir || candidate.exists()).then_some(candidate)
        });
        Ok(Self { path, event_log })
    }

    pub fn open_in_workspace(workspace: &CompanyWorkspace) -> AppResult<Self> {
        Self::open(workspace.tasks_path()?)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn open_canvas(&self) -> AppResult<(CommandEngine, Option<CanvasFile>)> {
        if !self.path.exists() {
            let mut engine = CommandEngine::new(new_task_document());
            engine.set_local_actor(actor());
            return Ok((engine, None));
        }
        let (document, file) = CanvasFile::open(&self.path)?;
        let mut engine = CommandEngine::new(document);
        engine.set_local_actor(actor());
        Ok((engine, Some(file)))
    }

    fn save_canvas(&self, engine: &CommandEngine, file: Option<CanvasFile>) -> AppResult<()> {
        match file {
            Some(mut file) => file.save(engine.document()),
            None => {
                if let Some(parent) = self.path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| storage_error("creating task canvas directory", error))?;
                }
                CanvasFile::save_as(&self.path, engine.document()).map(|_| ())
            }
        }
    }

    fn task_nodes(engine: &CommandEngine) -> AppResult<Vec<(NodeId, Task)>> {
        let mut tasks = Vec::new();
        for (key, node) in engine.nodes().iter() {
            let id = NodeId::from_u128(*key);
            if let Some(task) = decode_task(node)? {
                tasks.push((id, task));
            }
        }
        Ok(tasks)
    }

    fn find_node(engine: &CommandEngine, task_id: TaskId) -> AppResult<Option<(NodeId, Task)>> {
        for (id, task) in Self::task_nodes(engine)? {
            if task.id() == task_id {
                return Ok(Some((id, task)));
            }
        }
        Ok(None)
    }
}

impl TaskRepository for CanvasTaskRepository {
    fn event_log_path(&self) -> Option<&Path> {
        self.event_log.as_deref()
    }

    fn insert(&mut self, task: Task) -> AppResult<Task> {
        let (mut engine, file) = self.open_canvas()?;
        if Self::find_node(&engine, task.id())?.is_some() {
            return Err(
                AppError::new(ErrorCode::InvalidArgument, "task already exists")
                    .with_field("task_id", task.id().to_string()),
            );
        }
        let index = Self::task_nodes(&engine)?.len();
        let node_id = NodeId::new();
        let content = serialize_task(&task)?;
        submit(
            &mut engine,
            vec![],
            vec![
                ResolvedCommand::AddNode {
                    id: node_id,
                    kind: TASK_CANVAS_KIND,
                    parent: None,
                    position: u8::try_from(index % 255).unwrap_or(0),
                    transform: task_transform(index),
                },
                ResolvedCommand::SetNodeContent {
                    id: node_id,
                    content,
                    expected_version: 0,
                },
            ],
        )?;
        self.save_canvas(&engine, file)?;
        Ok(task)
    }

    fn get(&self, id: TaskId) -> AppResult<Task> {
        let (engine, _) = self.open_canvas()?;
        match Self::find_node(&engine, id)? {
            Some((_, task)) => Ok(task),
            None => Err(AppError::new(ErrorCode::ProjectNotFound, "task not found")
                .with_field("task_id", id.to_string())),
        }
    }

    fn update(&mut self, task: Task, expected_revision: u64) -> AppResult<Task> {
        let (mut engine, file) = self.open_canvas()?;
        let (node_id, stored) = Self::find_node(&engine, task.id())?.ok_or_else(|| {
            AppError::new(ErrorCode::ProjectNotFound, "task not found")
                .with_field("task_id", task.id().to_string())
        })?;
        if stored.revision() != expected_revision || task.revision() <= expected_revision {
            return Err(conflict_error(
                task.id(),
                expected_revision,
                stored.revision(),
            ));
        }
        let expected_version = engine.version_of(node_id);
        let content = serialize_task(&task)?;
        submit(
            &mut engine,
            vec![ReadSet::Node {
                id: node_id,
                version: expected_version,
            }],
            vec![ResolvedCommand::SetNodeContent {
                id: node_id,
                content,
                expected_version,
            }],
        )?;
        self.save_canvas(&engine, file)?;
        Ok(task)
    }

    fn list(&self) -> AppResult<Vec<Task>> {
        let (engine, _) = self.open_canvas()?;
        let mut tasks: Vec<Task> = Self::task_nodes(&engine)?
            .into_iter()
            .map(|(_, task)| task)
            .collect();
        tasks.sort_by_key(Task::id);
        Ok(tasks)
    }
}

/// Build a repository for the task canvas in a company workspace.
pub fn task_repository(config_root: &Path) -> AppResult<CanvasTaskRepository> {
    let workspace = CompanyWorkspace::new(config_root);
    CanvasTaskRepository::open_in_workspace(&workspace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::ledger::TaskLedger;

    #[test]
    fn tasks_are_stored_as_nodes_in_the_task_canvas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("company_tasks.graphite");
        let mut ledger = TaskLedger::new(CanvasTaskRepository::open(&path).unwrap());
        let task = ledger
            .create(Task::new("节点任务", None, None, Vec::new()).unwrap())
            .unwrap();
        let listed = ledger.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id(), task.id());
        assert!(path.is_file());
        let (document, _) = CanvasFile::open(&path).unwrap();
        let task_nodes = document
            .nodes()
            .iter()
            .filter(|(_, node)| node.kind == TASK_CANVAS_KIND)
            .count();
        assert_eq!(task_nodes, 1);
        let reopened = TaskLedger::new(CanvasTaskRepository::open(&path).unwrap());
        assert_eq!(reopened.get(task.id()).unwrap().title(), "节点任务");
    }

    #[test]
    fn task_canvas_updates_use_revisions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("company_tasks.graphite");
        let mut ledger = TaskLedger::new(CanvasTaskRepository::open(&path).unwrap());
        let created = ledger
            .create(
                Task::new("项目任务", None, None, Vec::new())
                    .unwrap()
                    .with_project(Some("PRJ-0001".into())),
            )
            .unwrap();
        let ready = ledger.mark_ready(created.id()).unwrap();
        assert_eq!(ready.revision(), 1);
        let error = ledger.set_project(created.id(), 0, None).unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleData);
        let unlinked = ledger.set_project(created.id(), 1, None).unwrap();
        assert_eq!(unlinked.revision(), 2);
        assert!(unlinked.project_id().is_none());
    }
}
