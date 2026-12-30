//! 员工总览目录：位于配置目录下的便携工程。
//!
//! 总览画布只保存公司元数据节点与员工节点；阅读与写入都通过
//! `pg-model` 的命令引擎和 `pg-storage` 的便携工程完成。本模块不依赖 UI。

pub mod compat;
mod compat_org;
mod edit;
mod fs;
mod profile_compat;
mod project;
mod project_compat;
mod project_store;
mod queries;
mod store;
mod tag_nodes;
#[cfg(test)]
mod tests;
mod validate;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use std::collections::BTreeMap;

use graphite_company_model::{
    CompanyMeta, DepartmentNode, EmployeeId, EmployeeNode, EmployeeRef, EmployeeTag,
    EmploymentStatus, ProjectId as CompanyProjectId, ProjectNode,
};
use pg_model::{AssetRef, DocumentId, NodeId, ProjectId};
use serde::Serialize;

pub use edit::EmployeeEdit;
pub use project::ProjectEdit;
pub use queries::{
    DirectoryCandidate, DirectoryContext, DirectoryContextMemory, DirectoryContextTag,
    DirectoryMemory, DirectoryTag, DirectoryTagTarget, DirectoryTagUse,
};

use crate::Model;
use fs::local_metadata;

pub(crate) const AGENT_DIR: &str = "agent-company";
pub(crate) const OVERVIEW_NAME: &str = "overview";
pub(crate) const OVERVIEW_CANVAS: &str = "overview.graphite";
pub(crate) const POINTER_FILE: &str = "agent_company.db";
pub(crate) const KEY_PROJECT: &str = "overview_project_id";
pub(crate) const KEY_CANVAS: &str = "overview_canvas_id";
pub(crate) const KEY_FOLDER: &str = "overview_folder";
const PILOT_DIR: &str = "agent-company/pilot/v2";

pub(crate) const DEFAULT_ROOT: &str = "公司";

/// 总览目录可预期的结构化错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryError {
    UnsupportedVersion {
        payload: &'static str,
        found: u32,
        expected: u32,
    },
    Corrupt(String),
    Stale(String),
    VersionConflict {
        node_id: NodeId,
        expected: u64,
        actual: u64,
    },
    Conflict(String),
    NotFound(String),
    Duplicate(String),
    Invalid(String),
    Rejected(String),
    Storage(String),
    Io(String),
}

impl fmt::Display for DirectoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion {
                payload,
                found,
                expected,
            } => write!(
                f,
                "{payload} 节点载荷版本 {found} 不受支持，当前支持 {expected}"
            ),
            Self::Corrupt(message)
            | Self::Stale(message)
            | Self::Conflict(message)
            | Self::NotFound(message)
            | Self::Duplicate(message)
            | Self::Invalid(message)
            | Self::Rejected(message)
            | Self::Storage(message)
            | Self::Io(message) => f.write_str(message),
            Self::VersionConflict {
                node_id,
                expected,
                actual,
            } => write!(
                f,
                "节点 {node_id} 已被更新（期望版本 {expected}，当前版本 {actual}），请刷新后再试"
            ),
        }
    }
}

impl std::error::Error for DirectoryError {}

/// 员工画布使用的只读 DTO，由总览快照与固定形象资产整理而来。
#[derive(Clone, Debug, serde::Serialize)]
pub struct Employee {
    pub id: String,
    pub display_number: String,
    pub name: String,
    pub department: String,
    pub title: String,
    pub status: String,
    pub reports_to: String,
    pub start_date: String,
    pub role_ids: Vec<String>,
    pub skills: Vec<String>,
    /// Stable skill ids aligned with [`Self::skills`] display labels.
    pub skill_ids: Vec<String>,
    pub reviews: usize,
    /// Persisted gallery center in overview-canvas coordinates, when placed.
    pub position: Option<(f64, f64)>,
    /// Content hash of the avatar asset, used to reuse parsed models and
    /// rendered portrait frames across refreshes.
    pub avatar_hash: Option<String>,
    #[serde(skip)]
    pub model: Option<Arc<Model>>,
    pub model_error: Option<String>,
}

/// 一致的总览画布快照。员工按 [`EmployeeId`] 升序保存；离任和未任命员工
/// 仍保留在 `employees` 中，画布列表应使用 [`Self::canvas_employees`]。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirectorySnapshot {
    pub meta: CompanyMeta,
    pub departments: Vec<DepartmentNode>,
    pub employees: Vec<EmployeeNode>,
    pub projects: Vec<ProjectNode>,
    pub refs: Vec<EmployeeRef>,
    #[serde(skip)]
    pub(crate) employee_tags: BTreeMap<EmployeeId, Vec<EmployeeTag>>,
    #[serde(skip)]
    pub(crate) employee_positions: BTreeMap<EmployeeId, pg_model::Point2D>,
    #[serde(skip)]
    pub(crate) project_positions: BTreeMap<CompanyProjectId, pg_model::Point2D>,
}

impl DirectorySnapshot {
    pub fn department(&self, id: i64) -> Option<&DepartmentNode> {
        self.departments
            .iter()
            .find(|department| department.id == id)
    }

    pub fn employee(&self, id: &EmployeeId) -> Option<&EmployeeNode> {
        self.employees
            .binary_search_by(|node| node.employee_id.cmp(id))
            .ok()
            .map(|index| &self.employees[index])
    }

    /// 所有仍在画布列表中的员工（试用或正式），按工号升序。
    pub fn canvas_employees(&self) -> Vec<EmployeeNode> {
        self.visible_employees().cloned().collect()
    }

    pub fn project(&self, id: &CompanyProjectId) -> Option<&ProjectNode> {
        self.projects
            .iter()
            .find(|project| project.project_id == *id)
    }

    pub fn projects_by_name(&self, name: &str) -> Vec<&ProjectNode> {
        self.projects
            .iter()
            .filter(|project| project.name == name)
            .collect()
    }

    pub fn project_position_of(&self, id: &CompanyProjectId) -> Option<(f64, f64)> {
        self.project_positions
            .get(id)
            .map(|point| (point.x.to_f64(), point.y.to_f64()))
    }

    pub fn tags_of(&self, id: &EmployeeId) -> &[EmployeeTag] {
        self.employee_tags.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn position_of(&self, id: &EmployeeId) -> Option<(f64, f64)> {
        self.employee_positions
            .get(id)
            .map(|point| (point.x.to_f64(), point.y.to_f64()))
    }

    pub fn visible_employees(&self) -> impl Iterator<Item = &EmployeeNode> {
        self.employees
            .iter()
            .filter(|node| is_canvas_visible(node.profile.status))
    }
}

/// 只有试用和正式员工进入画布列表；离任、未任命仍保留在目录数据中。
pub fn is_canvas_visible(status: EmploymentStatus) -> bool {
    matches!(status, EmploymentStatus::Trial | EmploymentStatus::Active)
}

/// 节点位置与版本，供字段级更新之外的乐观并发校验使用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeBinding {
    pub node_id: NodeId,
    pub version: u64,
}

/// 总览画布的只读/可写目录服务，以配置目录定位。
#[derive(Debug, Clone)]
pub struct EmployeeDirectory {
    config_root: PathBuf,
    overview_dir: PathBuf,
    pointer_path: PathBuf,
    project_id: ProjectId,
    canvas_id: DocumentId,
}

impl EmployeeDirectory {
    /// 按 `GRAPHITE_CONFIG_DIR` 或默认配置目录打开目录；首次打开会创建总览工程。
    pub fn open() -> Result<Self, DirectoryError> {
        let root = std::env::var_os("GRAPHITE_CONFIG_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(pg_config::FileConfigStore::default_directory);
        Self::open_at(&root)
    }

    pub fn open_at(config_root: &Path) -> Result<Self, DirectoryError> {
        let config_root = std::path::absolute(config_root)
            .map_err(|e| DirectoryError::Io(format!("无法定位配置目录，{e}")))?;
        let agent_dir = store::ensure_agent_dir(&config_root)?;
        let pointer_path = agent_dir.join(POINTER_FILE);
        let overview_dir = agent_dir.join(OVERVIEW_NAME);
        let fresh = !overview_dir
            .try_exists()
            .map_err(|e| DirectoryError::Io(e.to_string()))?;
        if fresh {
            reject_legacy_trial_dir(&config_root)?;
        }
        let conn = store::open_pointer_db(&pointer_path)?;
        let (project_id, canvas_id) = match local_metadata(&overview_dir) {
            Ok(meta) if meta.is_dir() => store::recover_existing_overview(&conn, &overview_dir)?,
            Ok(_) => {
                return Err(DirectoryError::Corrupt(format!(
                    "总览工程路径不是目录：{}",
                    overview_dir.display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                store::create_overview(&conn, &agent_dir, &overview_dir)?
            }
            Err(error) => return Err(DirectoryError::Io(format!("无法访问总览工程，{error}"))),
        };
        Ok(Self {
            config_root,
            overview_dir,
            pointer_path,
            project_id,
            canvas_id,
        })
    }

    pub fn config_root(&self) -> &Path {
        &self.config_root
    }

    pub fn overview_folder(&self) -> &Path {
        &self.overview_dir
    }

    pub fn project_canvas_path(&self, id: &CompanyProjectId) -> PathBuf {
        project_store::ProjectCanvasStore::canvas_path(&self.config_root, id)
    }

    pub fn pointer_database(&self) -> &Path {
        &self.pointer_path
    }

    pub fn project_id(&self) -> ProjectId {
        self.project_id
    }

    pub fn canvas_id(&self) -> DocumentId {
        self.canvas_id
    }

    /// 读取总览画布的一致快照，并校验元数据/员工节点的 schema_version 与工号格式。
    pub fn snapshot(&self) -> Result<DirectorySnapshot, DirectoryError> {
        Ok(store::load_parsed(self)?.snapshot)
    }

    pub fn meta_binding(&self) -> Result<NodeBinding, DirectoryError> {
        Ok(store::load_parsed(self)?.meta_binding)
    }

    pub fn employee_binding(&self, id: &EmployeeId) -> Result<NodeBinding, DirectoryError> {
        store::load_parsed(self)?
            .employee_bindings
            .get(id)
            .copied()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {id}")))
    }

    /// 按需读取员工固定形象字节。缺失或资产损坏只影响该员工。
    pub fn avatar_bytes(&self, id: &EmployeeId) -> Result<Vec<u8>, DirectoryError> {
        let loaded = store::load_loaded(self)?;
        let node = store::find_employee_node(&loaded.doc, id)?;
        let asset: AssetRef = node
            .avatar
            .ok_or_else(|| DirectoryError::NotFound(format!("员工 {id} 没有固定形象")))?;
        loaded
            .doc
            .assets()
            .get(&asset)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| {
                DirectoryError::Corrupt(format!("员工 {id} 的形象资产缺失，无法读取固定形象"))
            })
    }

    pub(crate) fn snap_meta_placeholder() -> CompanyMeta {
        CompanyMeta {
            schema_version: graphite_company_model::COMPANY_META_VERSION,
            root: DEFAULT_ROOT.to_owned(),
            skill_labels: Default::default(),
            tag_dictionary: Vec::new(),
            legacy_tag_targets: Vec::new(),
            target_tags: Vec::new(),
            archived_projects: Vec::new(),
        }
    }
}

fn reject_legacy_trial_dir(config_root: &Path) -> Result<(), DirectoryError> {
    use std::io::ErrorKind;
    match local_metadata(&config_root.join(PILOT_DIR)) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(DirectoryError::Rejected(
            "发现历史试用目录，已停止初始化。请改用独立配置目录".into(),
        )),
        Err(_) => Err(DirectoryError::Io(
            "无法确认历史试用库状态，已停止初始化".into(),
        )),
    }
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}
