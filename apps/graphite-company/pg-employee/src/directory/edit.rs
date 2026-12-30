//! 总览目录的写入接口。所有写操作在内存命令引擎中完成，最后一次保存；
//! 任一校验或冲突失败都不会留下部分写入。

mod memory;
mod org;
mod staff;
mod tags;

use graphite_company_model::CompanyContent;
use graphite_company_model::{
    CompanyMeta, DepartmentNode, EmployeeId, EmployeeNode, EmployeeProfile, EmployeeTag,
};
use pg_model::{AssetRef, CommandEngine, Point2D, ReadSet, ResolvedCommand};
use serde::{Deserialize, Serialize};

use super::store::{self, ACTOR_ID, LoadedDirectory, ParsedDirectory};
use super::{DirectoryError, EmployeeDirectory, NodeBinding};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmployeeEdit {
    pub name: String,
    pub direction: String,
    pub acting: Option<String>,
    pub manager_id: Option<EmployeeId>,
    pub role_ids: Vec<String>,
    pub skills: Vec<String>,
}

impl EmployeeEdit {
    pub fn from_profile(profile: &EmployeeProfile) -> Self {
        Self {
            name: profile.name.clone(),
            direction: profile.direction.clone(),
            acting: profile.acting.clone(),
            manager_id: profile.manager_id.clone(),
            role_ids: profile.role_ids.clone(),
            skills: profile.skills.clone(),
        }
    }

    pub(crate) fn matches_profile(&self, profile: &EmployeeProfile) -> bool {
        self == &Self::from_profile(profile)
    }

    pub(crate) fn apply_to(&self, profile: &mut EmployeeProfile) {
        profile.name = self.name.clone();
        profile.direction = self.direction.clone();
        profile.acting = self.acting.clone();
        profile.manager_id = self.manager_id.clone();
        profile.role_ids = self.role_ids.clone();
        profile.skills = self.skills.clone();
    }
}

pub(crate) struct EditSession {
    loaded: LoadedDirectory,
    parsed: ParsedDirectory,
    engine: CommandEngine,
    baseline: u64,
}

impl EditSession {
    pub(crate) fn begin(directory: &EmployeeDirectory) -> Result<Self, DirectoryError> {
        let loaded = store::load_loaded(directory)?;
        let baseline = loaded.doc.change_count();
        let parsed = store::parse_document(&loaded.doc)?;
        let mut engine = CommandEngine::new(loaded.doc.clone());
        engine.set_local_actor(ACTOR_ID);
        Ok(Self {
            loaded,
            parsed,
            engine,
            baseline,
        })
    }

    pub(crate) fn meta(&self) -> &CompanyMeta {
        &self.parsed.snapshot.meta
    }

    pub(crate) fn departments(&self) -> &[DepartmentNode] {
        &self.parsed.snapshot.departments
    }

    pub(crate) fn department(&self, id: i64) -> Option<&DepartmentNode> {
        self.parsed.snapshot.department(id)
    }

    pub(crate) fn employees(&self) -> &[EmployeeNode] {
        &self.parsed.snapshot.employees
    }

    pub(crate) fn employee(&self, id: &EmployeeId) -> Option<&EmployeeNode> {
        self.parsed.snapshot.employee(id)
    }

    pub(crate) fn tags(&self, id: &EmployeeId) -> &[EmployeeTag] {
        self.parsed.snapshot.tags_of(id)
    }

    pub(crate) fn set_employee_position(
        &mut self,
        id: &EmployeeId,
        x: f64,
        y: f64,
    ) -> Result<NodeBinding, DirectoryError> {
        let binding = self
            .binding(id)
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {id}")))?;
        let mut transform = self
            .engine
            .nodes()
            .get(binding.node_id)
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {id}")))?
            .transform;
        transform.position = Point2D::from_f64(x, y);
        store::submit_commands(
            &mut self.engine,
            vec![],
            vec![ResolvedCommand::SetTransform {
                id: binding.node_id,
                transform,
            }],
        )?;
        let binding = NodeBinding {
            node_id: binding.node_id,
            version: self.engine.version_of(binding.node_id),
        };
        self.parsed.employee_bindings.insert(id.clone(), binding);
        self.parsed
            .snapshot
            .employee_positions
            .insert(id.clone(), Point2D::from_f64(x, y));
        Ok(binding)
    }

    pub(crate) fn set_employee_tags(
        &mut self,
        id: &EmployeeId,
        tags: Vec<EmployeeTag>,
    ) -> Result<NodeBinding, DirectoryError> {
        let binding = self
            .binding(id)
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {id}")))?;
        let expected = self.engine.version_of(binding.node_id);
        let encoded = super::tag_nodes::encode(&tags);
        store::submit_commands(
            &mut self.engine,
            vec![ReadSet::Node {
                id: binding.node_id,
                version: expected,
            }],
            vec![ResolvedCommand::SetNodeTags {
                id: binding.node_id,
                tags: encoded,
            }],
        )?;
        let binding = NodeBinding {
            node_id: binding.node_id,
            version: self.engine.version_of(binding.node_id),
        };
        self.parsed.employee_bindings.insert(id.clone(), binding);
        self.parsed.snapshot.employee_tags.insert(id.clone(), tags);
        Ok(binding)
    }

    pub(crate) fn binding(&self, id: &EmployeeId) -> Option<NodeBinding> {
        self.parsed.employee_bindings.get(id).copied()
    }

    pub(crate) fn current_meta_version(&self) -> u64 {
        self.engine.version_of(self.parsed.meta_binding.node_id)
    }

    pub(crate) fn set_meta(&mut self, meta: CompanyMeta) -> Result<NodeBinding, DirectoryError> {
        let expected = self.current_meta_version();
        self.set_meta_at_version(meta, expected)
    }

    pub(crate) fn set_meta_at_version(
        &mut self,
        meta: CompanyMeta,
        expected_version: u64,
    ) -> Result<NodeBinding, DirectoryError> {
        super::validate::validate_meta(&meta).map_err(DirectoryError::Invalid)?;
        let node_id = self.parsed.meta_binding.node_id;
        let version = store::set_content(
            &mut self.engine,
            node_id,
            expected_version,
            CompanyContent::Organization(Box::new(meta.clone())),
        )?;
        let binding = NodeBinding { node_id, version };
        self.parsed.meta_binding = binding;
        self.parsed.snapshot.meta = meta;
        Ok(binding)
    }

    fn department_node_id(&self, department_id: Option<i64>) -> Option<pg_model::NodeId> {
        let department_id = department_id?;
        self.parsed
            .department_bindings
            .get(&department_id)
            .map(|binding| binding.node_id)
    }

    fn sync_parent(
        &mut self,
        node_id: pg_model::NodeId,
        parent: Option<pg_model::NodeId>,
    ) -> Result<(), DirectoryError> {
        store::set_parent(&mut self.engine, node_id, parent)
    }

    pub(crate) fn put_department(
        &mut self,
        node: DepartmentNode,
        expected_version: Option<u64>,
    ) -> Result<NodeBinding, DirectoryError> {
        let id = node.id;
        let value = CompanyContent::Department(Box::new(node.clone()));
        let binding = if let Some(existing) = self.parsed.department_bindings.get(&id).copied() {
            let expected =
                expected_version.unwrap_or_else(|| self.engine.version_of(existing.node_id));
            let version = store::set_content(&mut self.engine, existing.node_id, expected, value)?;
            let binding = NodeBinding {
                node_id: existing.node_id,
                version,
            };
            self.parsed.department_bindings.insert(id, binding);
            let index = self
                .parsed
                .snapshot
                .departments
                .binary_search_by_key(&id, |item| item.id)
                .map_err(|_| DirectoryError::Corrupt(format!("部门快照缺少 {id}")))?;
            self.parsed.snapshot.departments[index] = node;
            binding
        } else {
            if expected_version.is_some() {
                return Err(DirectoryError::NotFound(format!("找不到部门节点 {id}")));
            }
            let binding = store::add_content(&mut self.engine, value)?;
            self.parsed.department_bindings.insert(id, binding);
            let position = self
                .parsed
                .snapshot
                .departments
                .binary_search_by_key(&id, |item| item.id)
                .unwrap_or_else(|index| index);
            self.parsed.snapshot.departments.insert(position, node);
            binding
        };
        let parent = self.department_node_id(
            self.parsed
                .snapshot
                .departments
                .iter()
                .find(|item| item.id == id)
                .and_then(|item| item.parent_id),
        );
        self.sync_parent(binding.node_id, parent)?;
        Ok(binding)
    }

    pub(crate) fn remove_department(
        &mut self,
        id: i64,
        expected_version: Option<u64>,
    ) -> Result<(), DirectoryError> {
        let binding = self
            .parsed
            .department_bindings
            .get(&id)
            .copied()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到部门节点 {id}")))?;
        let expected = expected_version.unwrap_or_else(|| self.engine.version_of(binding.node_id));
        store::remove_node(&mut self.engine, binding.node_id, expected)?;
        self.parsed.department_bindings.remove(&id);
        if let Ok(index) = self
            .parsed
            .snapshot
            .departments
            .binary_search_by_key(&id, |item| item.id)
        {
            self.parsed.snapshot.departments.remove(index);
        }
        Ok(())
    }

    pub(crate) fn put_employee(
        &mut self,
        node: EmployeeNode,
        expected_version: Option<u64>,
    ) -> Result<NodeBinding, DirectoryError> {
        let id = node.employee_id.clone();
        let value = CompanyContent::Employee(Box::new(node.clone()));
        let binding = if let Some(existing) = self.binding(&id) {
            let expected =
                expected_version.unwrap_or_else(|| self.engine.version_of(existing.node_id));
            let version = store::set_content(&mut self.engine, existing.node_id, expected, value)?;
            let binding = NodeBinding {
                node_id: existing.node_id,
                version,
            };
            self.parsed.employee_bindings.insert(id.clone(), binding);
            let index = self
                .parsed
                .snapshot
                .employees
                .binary_search_by(|item| item.employee_id.cmp(&id))
                .map_err(|_| DirectoryError::Corrupt(format!("员工快照缺少 {id}")))?;
            self.parsed.snapshot.employees[index] = node;
            binding
        } else {
            if expected_version.is_some() {
                return Err(DirectoryError::NotFound(format!("找不到员工节点 {id}")));
            }
            let binding = store::add_content(&mut self.engine, value)?;
            self.parsed.employee_bindings.insert(id.clone(), binding);
            self.parsed
                .snapshot
                .employee_tags
                .insert(id.clone(), Vec::new());
            let position = self
                .parsed
                .snapshot
                .employees
                .binary_search_by(|item| item.employee_id.cmp(&id))
                .unwrap_or_else(|index| index);
            self.parsed.snapshot.employees.insert(position, node);
            binding
        };
        let department_id = self
            .parsed
            .snapshot
            .employees
            .iter()
            .find(|item| item.employee_id == id)
            .and_then(|item| item.profile.department.as_ref().map(|dept| dept.id));
        let parent = self.department_node_id(department_id);
        self.sync_parent(binding.node_id, parent)?;
        Ok(binding)
    }

    pub(crate) fn remove_employee(
        &mut self,
        id: &EmployeeId,
        expected_version: Option<u64>,
    ) -> Result<(), DirectoryError> {
        let binding = self
            .binding(id)
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {id}")))?;
        let expected = expected_version.unwrap_or_else(|| self.engine.version_of(binding.node_id));
        store::remove_node(&mut self.engine, binding.node_id, expected)?;
        self.parsed.employee_bindings.remove(id);
        self.parsed.snapshot.employee_tags.remove(id);
        if let Ok(index) = self
            .parsed
            .snapshot
            .employees
            .binary_search_by(|item| item.employee_id.cmp(id))
        {
            self.parsed.snapshot.employees.remove(index);
        }
        Ok(())
    }

    pub(crate) fn put_asset(&mut self, bytes: &[u8]) -> AssetRef {
        self.engine.put_asset("model/gltf-binary", bytes)
    }

    pub(crate) fn commit(self, directory: &EmployeeDirectory) -> Result<(), DirectoryError> {
        let document = store::finish_engine(self.engine);
        if document.change_count() == self.baseline {
            return Ok(());
        }
        store::save_changed_document(directory, &self.loaded, self.baseline, &document)
    }
}
