use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::tag_nodes;
use graphite_company_model::{
    CONTENT_VERSION, CompanyContent, CompanyMeta, ContentError, DISPLAY_CARD, DepartmentNode,
    EMPLOYEE_REF_VERSION, EmployeeId, EmployeeNode, EmployeeRef, ProjectId as CompanyProjectId,
    ProjectNode,
};
use pg_model::{
    Action, ActorId, Attributes, Command, CommandEngine, Conflict, Decision, Document, DocumentId,
    EngineError, EventId, NodeId, Policy, Principal, PrincipalKind, ProjectId, ReadSet,
    ResolvedCommand, Transaction, TransactionId, Transform2D,
};
use pg_storage::SqliteProjectStore;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use super::fs::{check_dir, local_metadata, local_root};
use super::{
    AGENT_DIR, DirectoryError, DirectorySnapshot, EmployeeDirectory, KEY_CANVAS, KEY_FOLDER,
    KEY_PROJECT, NodeBinding, OVERVIEW_CANVAS, OVERVIEW_NAME, project_store::ProjectCanvasStore,
};

pub(crate) const ACTOR_ID: ActorId = ActorId::from_u128(1);
const FOLDER_POINTER: &str = "agent-company/overview";

pub(crate) struct LoadedDirectory {
    pub store: SqliteProjectStore,
    pub doc: Document,
}

pub(crate) struct ParsedDirectory {
    pub snapshot: DirectorySnapshot,
    pub meta_binding: NodeBinding,
    pub legacy_departments: bool,
    pub department_bindings: BTreeMap<i64, NodeBinding>,
    pub employee_bindings: BTreeMap<EmployeeId, NodeBinding>,
}

pub(crate) fn ensure_agent_dir(config_root: &Path) -> Result<PathBuf, DirectoryError> {
    if !local_root(config_root) {
        return Err(DirectoryError::Invalid("配置目录须为本地目录".into()));
    }
    match local_metadata(config_root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(DirectoryError::Invalid(format!(
                "配置目录不是目录：{}",
                config_root.display()
            )));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(config_root)
                .map_err(|e| DirectoryError::Io(format!("无法创建配置目录，{e}")))?;
        }
        Err(error) => return Err(DirectoryError::Io(format!("无法访问配置目录，{error}"))),
    }
    let agent = config_root.join(AGENT_DIR);
    match local_metadata(&agent) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(DirectoryError::Invalid(format!(
                "公司目录路径不是目录：{}",
                agent.display()
            )));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            fs::create_dir(&agent)
                .map_err(|e| DirectoryError::Io(format!("无法创建公司目录，{e}")))?;
            check_dir(&agent).map_err(|e| DirectoryError::Io(format!("公司目录无效，{e}")))?;
        }
        Err(error) => return Err(DirectoryError::Io(format!("无法访问公司目录，{error}"))),
    }
    Ok(agent)
}

pub(crate) fn open_pointer_db(path: &Path) -> Result<Connection, DirectoryError> {
    match local_metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return Err(DirectoryError::Corrupt(format!(
                "目录指针库不是普通文件：{}",
                path.display()
            )));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(DirectoryError::Io(format!("无法访问目录指针库，{error}"))),
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|e| DirectoryError::Storage(format!("无法打开目录指针库，{e}")))?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|e| DirectoryError::Storage(format!("设置目录指针库等待超时失败，{e}")))?;
    conn.pragma_update(None, "trusted_schema", false)
        .map_err(|e| DirectoryError::Storage(format!("设置目录指针库选项失败，{e}")))?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS company_meta (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         ) STRICT;",
    )
    .map_err(|e| DirectoryError::Storage(format!("初始化目录指针表失败，{e}")))?;
    Ok(conn)
}

pub(crate) fn pointer_get(conn: &Connection, key: &str) -> Result<Option<String>, DirectoryError> {
    conn.query_row(
        "SELECT value FROM company_meta WHERE key=?1",
        [key],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| DirectoryError::Storage(format!("读取目录指针 {key} 失败，{e}")))
}

pub(crate) fn pointer_set_many(
    conn: &Connection,
    entries: &[(&str, &str)],
) -> Result<(), DirectoryError> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| DirectoryError::Storage(format!("开始目录指针事务失败，{e}")))?;
    for (key, value) in entries {
        tx.execute(
            "INSERT INTO company_meta(key,value) VALUES (?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            (key, value),
        )
        .map_err(|e| DirectoryError::Storage(format!("写入目录指针 {key} 失败，{e}")))?;
    }
    tx.commit()
        .map_err(|e| DirectoryError::Storage(format!("提交目录指针失败，{e}")))
}

fn storage_error(context: &str, error: impl std::fmt::Display) -> DirectoryError {
    DirectoryError::Storage(format!("{context}，{error}"))
}

pub(crate) fn recover_existing_overview(
    conn: &Connection,
    overview_dir: &Path,
) -> Result<(ProjectId, DocumentId), DirectoryError> {
    check_dir(overview_dir)
        .map_err(|e| DirectoryError::Corrupt(format!("总览工程目录无效，{e}")))?;
    let (_store, manifest) = SqliteProjectStore::open_folder(overview_dir)
        .map_err(|e| storage_error("无法打开已有总览工程", e))?;
    if manifest.canvas_ids.len() != 1 {
        return Err(DirectoryError::Corrupt(format!(
            "总览工程应只有一个画布，实际为 {} 个",
            manifest.canvas_ids.len()
        )));
    }
    let project_id = manifest.id;
    let canvas_id = manifest.canvas_ids[0];
    if let Some(raw) = pointer_get(conn, KEY_PROJECT)? {
        let stored = ProjectId::parse(&raw)
            .map_err(|_| DirectoryError::Corrupt("目录指针中的工程编号无效".into()))?;
        if stored != project_id {
            return Err(DirectoryError::Stale(
                "目录指针与已有总览工程不一致，已停止打开".into(),
            ));
        }
    }
    if let Some(raw) = pointer_get(conn, KEY_CANVAS)? {
        let stored = DocumentId::parse(&raw)
            .map_err(|_| DirectoryError::Corrupt("目录指针中的画布编号无效".into()))?;
        if stored != canvas_id {
            return Err(DirectoryError::Stale(
                "画布指针与已有总览工程不一致，已停止打开".into(),
            ));
        }
    }
    if let Some(folder) = pointer_get(conn, KEY_FOLDER)?
        && folder != FOLDER_POINTER
    {
        return Err(DirectoryError::Stale(
            "总览工程指针路径与当前目录不一致，已停止打开".into(),
        ));
    }
    pointer_set_many(
        conn,
        &[
            (KEY_PROJECT, &project_id.to_string()),
            (KEY_CANVAS, &canvas_id.to_string()),
            (KEY_FOLDER, FOLDER_POINTER),
        ],
    )?;
    Ok((project_id, canvas_id))
}

pub(crate) fn create_overview(
    conn: &Connection,
    agent_dir: &Path,
    overview_dir: &Path,
) -> Result<(ProjectId, DocumentId), DirectoryError> {
    if pointer_get(conn, KEY_PROJECT)?.is_some() || pointer_get(conn, KEY_CANVAS)?.is_some() {
        return Err(DirectoryError::Stale(
            "总览工程目录缺失但指针仍存在，已停止重建以保留原数据".into(),
        ));
    }
    let meta = EmployeeDirectory::snap_meta_placeholder();
    let document = create_initial_document(&meta)?;
    let (store, manifest) = SqliteProjectStore::create_folder_with_canvas(
        agent_dir,
        OVERVIEW_NAME,
        &document,
        Path::new(OVERVIEW_CANVAS),
    )
    .map_err(|e| storage_error("无法创建总览工程", e))?;
    drop(store);
    if manifest.canvas_ids != [document.id] {
        return Err(DirectoryError::Corrupt("新建总览工程未登记唯一画布".into()));
    }
    let project_id = manifest.id;
    let canvas_id = document.id;
    pointer_set_many(
        conn,
        &[
            (KEY_PROJECT, &project_id.to_string()),
            (KEY_CANVAS, &canvas_id.to_string()),
            (KEY_FOLDER, FOLDER_POINTER),
        ],
    )?;
    let _ = overview_dir;
    Ok((project_id, canvas_id))
}

pub(crate) fn create_initial_document(meta: &CompanyMeta) -> Result<Document, DirectoryError> {
    let mut doc = Document::new(DocumentId::new());
    doc.register_principal(Principal::new(ACTOR_ID, PrincipalKind::Service));
    doc.policies_mut().add(Policy {
        id: "directory-allow".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Read, Action::Write, Action::Create, Action::Delete],
    });
    let mut engine = CommandEngine::new(doc);
    engine.set_local_actor(ACTOR_ID);
    add_content(
        &mut engine,
        CompanyContent::Organization(Box::new(meta.clone())),
    )?;
    Ok(finish_engine(engine))
}

pub(crate) fn finish_engine(mut engine: CommandEngine) -> Document {
    engine.drain_pending_edits();
    engine.document().clone()
}

fn map_engine_error(error: EngineError) -> DirectoryError {
    match error {
        EngineError::Document(Conflict::VersionMismatch {
            id,
            expected,
            actual,
        }) => DirectoryError::VersionConflict {
            node_id: id,
            expected,
            actual,
        },
        EngineError::Document(Conflict::Invalid { reason }) if reason == "permission denied" => {
            DirectoryError::Rejected("总览画布缺少写入权限策略，已拒绝写入".into())
        }
        EngineError::Document(Conflict::Invalid { reason }) => {
            DirectoryError::Rejected(format!("总览画布拒绝写入：{reason}"))
        }
        EngineError::Plugin(error) => {
            DirectoryError::Rejected(format!("总览画布插件拒绝写入：{error}"))
        }
        EngineError::Document(Conflict::MissingDependency { transaction }) => {
            DirectoryError::Rejected(format!("总览画布缺少事务依赖 {transaction}"))
        }
    }
}

pub(super) fn submit_commands(
    engine: &mut CommandEngine,
    reads: Vec<ReadSet>,
    payloads: Vec<ResolvedCommand>,
) -> Result<(), DirectoryError> {
    let tx = TransactionId::new();
    let commands = payloads
        .into_iter()
        .map(|payload| {
            Command::new(
                EventId::new(),
                tx,
                ACTOR_ID,
                engine.revision_for(ACTOR_ID),
                reads.clone(),
                payload,
            )
        })
        .collect();
    engine
        .submit(Transaction::new(tx, ACTOR_ID, commands))
        .map_err(map_engine_error)
}

fn content_error(error: ContentError) -> DirectoryError {
    match error {
        ContentError::UnsupportedVersion(found) => DirectoryError::UnsupportedVersion {
            payload: "company",
            found,
            expected: CONTENT_VERSION,
        },
        _ => DirectoryError::Corrupt(format!("公司节点内容无效，{error:?}")),
    }
}

pub(crate) fn add_content(
    engine: &mut CommandEngine,
    value: CompanyContent,
) -> Result<NodeBinding, DirectoryError> {
    let id = NodeId::new();
    let content = value.content().map_err(content_error)?;
    submit_commands(
        engine,
        vec![],
        vec![
            ResolvedCommand::AddNode {
                id,
                kind: value.kind(),
                parent: None,
                position: 0,
                transform: Transform2D::identity(),
            },
            ResolvedCommand::SetNodeContent {
                id,
                content,
                expected_version: 0,
            },
        ],
    )?;
    Ok(NodeBinding {
        node_id: id,
        version: engine.version_of(id),
    })
}

pub(crate) fn set_content(
    engine: &mut CommandEngine,
    id: NodeId,
    expected_version: u64,
    value: CompanyContent,
) -> Result<u64, DirectoryError> {
    let node = engine
        .nodes()
        .get(id)
        .ok_or_else(|| DirectoryError::NotFound("目录节点不存在".into()))?;
    let current = CompanyContent::read(node).map_err(content_error)?;
    if std::mem::discriminant(&current) != std::mem::discriminant(&value)
        || current.employee_id() != value.employee_id()
    {
        return Err(DirectoryError::Rejected("目录对象不匹配".into()));
    }
    let content = value.content().map_err(content_error)?;
    submit_commands(
        engine,
        vec![],
        vec![ResolvedCommand::SetNodeContent {
            id,
            content,
            expected_version,
        }],
    )?;
    Ok(engine.version_of(id))
}

pub(crate) fn set_parent(
    engine: &mut CommandEngine,
    node_id: NodeId,
    parent: Option<NodeId>,
) -> Result<(), DirectoryError> {
    if engine.nodes().get(node_id).and_then(|node| node.parent) == parent {
        return Ok(());
    }
    let position = parent
        .and_then(|parent| engine.nodes().get(parent).map(|node| node.children.len()))
        .unwrap_or(0);
    submit_commands(
        engine,
        vec![],
        vec![ResolvedCommand::SetParent {
            id: node_id,
            parent,
            position: u8::try_from(position).unwrap_or(0),
        }],
    )
}

pub(crate) fn remove_node(
    engine: &mut CommandEngine,
    node_id: NodeId,
    expected_version: u64,
) -> Result<(), DirectoryError> {
    submit_commands(
        engine,
        vec![ReadSet::Node {
            id: node_id,
            version: expected_version,
        }],
        vec![ResolvedCommand::RemoveNode { id: node_id }],
    )
}

pub(crate) fn load_loaded(
    directory: &EmployeeDirectory,
) -> Result<LoadedDirectory, DirectoryError> {
    let (store, manifest) = SqliteProjectStore::open_folder(directory.overview_folder())
        .map_err(|e| storage_error("无法打开总览工程", e))?;
    if manifest.id != directory.project_id() {
        return Err(DirectoryError::Stale(
            "总览工程编号与目录指针不一致，请刷新".into(),
        ));
    }
    if manifest.canvas_ids != [directory.canvas_id()] {
        return Err(DirectoryError::Stale(
            "总览工程画布与目录指针不一致，请刷新".into(),
        ));
    }
    let doc = store
        .load_canvas(directory.project_id(), directory.canvas_id())
        .map_err(|e| storage_error("加载总览画布失败", e))?;
    Ok(LoadedDirectory { store, doc })
}

pub(crate) fn save_changed_document(
    directory: &EmployeeDirectory,
    loaded: &LoadedDirectory,
    baseline_clock: u64,
    document: &Document,
) -> Result<(), DirectoryError> {
    let current = loaded
        .store
        .load_canvas(directory.project_id(), directory.canvas_id())
        .map_err(|e| storage_error("核对总览画布失败", e))?;
    if current.change_count() != baseline_clock {
        return Err(DirectoryError::Stale(
            "总览画布已被其他操作更新，请刷新后再试".into(),
        ));
    }
    loaded
        .store
        .save_canvas(directory.project_id(), document)
        .map_err(|e| storage_error("保存总览画布失败", e))
}

pub(crate) fn parse_document(document: &Document) -> Result<ParsedDirectory, DirectoryError> {
    let mut meta: Option<(CompanyMeta, NodeBinding)> = None;
    let mut employees: BTreeMap<
        EmployeeId,
        (
            EmployeeNode,
            NodeBinding,
            Vec<pg_model::NodeTag>,
            Option<pg_model::Point2D>,
        ),
    > = BTreeMap::new();
    let mut projects: BTreeMap<
        CompanyProjectId,
        (ProjectNode, NodeBinding, Option<pg_model::Point2D>),
    > = BTreeMap::new();
    let mut departments: BTreeMap<i64, (DepartmentNode, NodeBinding)> = BTreeMap::new();
    let mut refs = Vec::new();
    for (key, node) in document.nodes().iter() {
        let node_id = NodeId::from_u128(*key);
        let version = document.version_of(node_id);
        let binding = NodeBinding { node_id, version };
        if node.kind == pg_model::GROUP_KIND {
            match CompanyContent::read(node) {
                Ok(CompanyContent::Department(value)) => {
                    let id = value.id;
                    if departments.insert(id, (*value, binding)).is_some() {
                        return Err(DirectoryError::Corrupt(format!(
                            "总览画布包含重复的部门节点 {id}"
                        )));
                    }
                }
                Ok(_) | Err(_) => continue,
            }
            continue;
        }
        if node.kind != DISPLAY_CARD {
            continue;
        }
        match CompanyContent::read(node).map_err(content_error)? {
            CompanyContent::Organization(value) => {
                if meta.replace((*value, binding)).is_some() {
                    return Err(DirectoryError::Corrupt(
                        "总览画布包含多个公司元数据节点".into(),
                    ));
                }
            }
            CompanyContent::Employee(mut value) => {
                let id = value.employee_id.clone();
                if value.profile.display_number.is_empty() {
                    value.profile.display_number = id.to_string();
                }
                let position = (node.transform != pg_model::Transform2D::identity())
                    .then_some(node.transform.position);
                if employees
                    .insert(id.clone(), (*value, binding, node.tags.clone(), position))
                    .is_some()
                {
                    return Err(DirectoryError::Corrupt(format!(
                        "总览画布包含重复的员工节点 {id}"
                    )));
                }
            }
            CompanyContent::Project(value) => {
                let id = value.project_id.clone();
                let position = (node.transform != pg_model::Transform2D::identity())
                    .then_some(node.transform.position);
                if projects
                    .insert(id.clone(), (*value, binding, position))
                    .is_some()
                {
                    return Err(DirectoryError::Corrupt(format!(
                        "总览画布包含重复的项目节点 {id}"
                    )));
                }
            }
            CompanyContent::Reference(employee_id) => refs.push(EmployeeRef {
                schema_version: EMPLOYEE_REF_VERSION,
                employee_id,
            }),
            CompanyContent::Department(_) => continue,
            _ => return Err(DirectoryError::Corrupt("目录节点类型不匹配".into())),
        }
    }
    let (mut meta, meta_binding) =
        meta.ok_or_else(|| DirectoryError::Corrupt("总览画布缺少公司元数据节点".into()))?;
    let mut legacy_departments = Vec::new();
    if departments.is_empty() && (!meta.departments.is_empty() || !meta.roles.is_empty()) {
        for department in &meta.departments {
            let mut node =
                DepartmentNode::new(department.id, department.name.clone(), department.parent_id);
            node.roles = meta
                .roles
                .iter()
                .filter(|role| role.department_id == department.id)
                .cloned()
                .collect();
            legacy_departments.push(node);
        }
    }
    let legacy = !legacy_departments.is_empty();
    if !meta.departments.is_empty() || !meta.roles.is_empty() {
        meta.departments.clear();
        meta.roles.clear();
    }
    let mut employee_bindings = BTreeMap::new();
    let mut employee_list = Vec::with_capacity(employees.len());
    let mut employee_tags = BTreeMap::new();
    let mut employee_positions = BTreeMap::new();
    let mut project_list = Vec::with_capacity(projects.len());
    let mut project_positions = BTreeMap::new();
    let mut department_bindings = BTreeMap::new();
    let mut department_list = Vec::with_capacity(departments.len());
    for (id, (payload, binding, tags, position)) in employees {
        employee_tags.insert(id.clone(), tag_nodes::decode(&meta.tag_dictionary, &tags));
        if let Some(position) = position {
            employee_positions.insert(id.clone(), position);
        }
        employee_bindings.insert(id, binding);
        employee_list.push(payload);
    }
    for (id, (payload, binding, position)) in projects {
        if let Some(position) = position {
            project_positions.insert(id.clone(), position);
        }
        let _ = binding;
        project_list.push(payload);
    }
    for (id, (payload, binding)) in departments {
        department_bindings.insert(id, binding);
        department_list.push(payload);
    }
    department_list.extend(legacy_departments);
    department_list.sort_by_key(|department| department.id);
    refs.sort_by(|a, b| a.employee_id.cmp(&b.employee_id));
    Ok(ParsedDirectory {
        snapshot: DirectorySnapshot {
            meta,
            departments: department_list,
            employees: employee_list,
            projects: project_list,
            refs,
            employee_tags,
            employee_positions,
            project_positions,
        },
        meta_binding,
        legacy_departments: legacy,
        department_bindings,
        employee_bindings,
    })
}

pub(crate) fn load_parsed(
    directory: &EmployeeDirectory,
) -> Result<ParsedDirectory, DirectoryError> {
    let loaded = load_loaded(directory)?;
    let mut parsed = parse_document(&loaded.doc)?;
    let canvas_projects = ProjectCanvasStore::new(directory.config_root()).list()?;
    if !canvas_projects.is_empty() {
        let mut projects: BTreeMap<CompanyProjectId, ProjectNode> = parsed
            .snapshot
            .projects
            .into_iter()
            .map(|project| (project.project_id.clone(), project))
            .collect();
        for project in canvas_projects {
            projects.insert(project.project_id.clone(), project);
        }
        parsed.snapshot.projects = projects.into_values().collect();
    }
    Ok(parsed)
}

pub(crate) fn find_employee_node(
    document: &Document,
    id: &EmployeeId,
) -> Result<EmployeeNode, DirectoryError> {
    parse_document(document)?
        .snapshot
        .employees
        .into_iter()
        .find(|employee| employee.employee_id == *id)
        .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {id}")))
}
