//! graphite-company 员工数据的最小端口：界面只依赖此 trait 与 compat DTO，
//! 具体实现 `DirectoryStore` 只转调 `EmployeeDirectory` 的兼容适配器，
//! 不接触目录存储细节。

use pg_employee::{
    directory::Employee,
    directory::compat::{
        Department, DirectoryCompany, Organization, Profile, RoleInfo, StaffEdit, Tag,
    },
    memory::Memory,
};

// 端口方法由界面与集成测试共同使用；非测试构建下未被界面直接调用的方法仍需保留。
#[allow(dead_code)]
pub(crate) trait EmployeeStore: Clone + Send + Sync {
    fn employees(&self) -> Result<Vec<Employee>, String>;
    fn profiles(&self) -> Result<Vec<Profile>, String>;
    fn profile(&self, key: &str, by_name: bool) -> Result<Profile, String>;
    fn organization(&self) -> Result<Organization, String>;
    fn tags(&self) -> Result<Vec<Tag>, String>;
    fn departments(&self) -> Result<Vec<String>, String>;

    fn find_memories(
        &self,
        employee: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String>;
    fn recall(
        &self,
        employee: &str,
        project: &str,
        module: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String>;

    fn edit_staff(&self, employee_id: &str, edit: &StaffEdit) -> Result<(), String>;
    fn edit_staff_if_current(
        &self,
        employee_id: &str,
        expected: &StaffEdit,
        edit: &StaffEdit,
    ) -> Result<(), String>;
    fn set_employee_position(&self, employee_id: &str, x: f64, y: f64) -> Result<(), String>;
    fn dismiss_employee(&self, employee_id: &str) -> Result<(), String>;
    fn set_department(&self, employee_id: &str, department: Option<&str>) -> Result<(), String>;
    fn add_trial(&self, edit: &StaffEdit) -> Result<String, String>;

    fn set_root_name(&self, name: &str) -> Result<(), String>;
    fn set_root_name_if_current(&self, expected: &str, name: &str) -> Result<(), String>;
    fn add_department(&self, name: &str, parent_id: Option<i64>) -> Result<i64, String>;
    fn edit_department(&self, id: i64, name: &str, parent_id: Option<i64>) -> Result<(), String>;
    fn edit_department_if_current(
        &self,
        expected: &Department,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), String>;
    fn add_role(&self, id: &str, title: &str, department_id: i64) -> Result<(), String>;
    fn edit_role(&self, id: &str, title: &str, department_id: i64) -> Result<(), String>;
    fn edit_role_if_current(
        &self,
        expected: &RoleInfo,
        title: &str,
        department_id: i64,
    ) -> Result<(), String>;

    fn create_tag(&self, name: &str, description: &str) -> Result<i64, String>;
    fn edit_tag(&self, id: i64, name: &str, description: &str) -> Result<(), String>;
    fn assign_tag(
        &self,
        employee_id: &str,
        kind: &str,
        name: &str,
        description: &str,
        evidence: Option<&str>,
    ) -> Result<(), String>;
    fn link_employee_tag_if_current(
        &self,
        employee_id: &str,
        tag_id: i64,
        expected_name: &str,
        expected_description: &str,
        kind: &str,
        evidence: Option<&str>,
    ) -> Result<(), String>;
    fn remove_tag(&self, employee_id: &str, tag_id: i64) -> Result<(), String>;
    fn tag_uses(&self, id: i64) -> Result<Vec<pg_employee::directory::compat::TagUse>, String>;

    fn remember(
        &self,
        employee_id: &str,
        project: &str,
        module: &str,
        summary: &str,
        evidence: &str,
    ) -> Result<i64, String>;
    fn verify_memory(&self, employee_id: &str, id: i64) -> Result<(), String>;
    fn supersede_memory(&self, employee_id: &str, old_id: i64, new_id: i64) -> Result<(), String>;
    fn forget_memory(&self, employee_id: &str, id: i64) -> Result<(), String>;
    fn archive_project(&self, project: &str) -> Result<usize, String>;
    fn restore_project(&self, project: &str) -> Result<usize, String>;
}

/// 基于 `EmployeeDirectory` 兼容适配器的具体存储端口实现。
#[derive(Clone, Debug)]
pub(crate) struct DirectoryStore {
    company: DirectoryCompany,
}

impl DirectoryStore {
    pub(crate) fn open() -> Result<Self, String> {
        Ok(Self {
            company: DirectoryCompany::open()?,
        })
    }

    #[allow(dead_code)] // 集成测试核对存储位置时使用。
    pub(crate) fn path(&self) -> std::path::PathBuf {
        self.company.path()
    }
}

impl EmployeeStore for DirectoryStore {
    fn employees(&self) -> Result<Vec<Employee>, String> {
        self.company.employees()
    }
    fn profiles(&self) -> Result<Vec<Profile>, String> {
        self.company.profiles()
    }
    fn profile(&self, key: &str, by_name: bool) -> Result<Profile, String> {
        self.company.profile(key, by_name)
    }
    fn organization(&self) -> Result<Organization, String> {
        self.company.organization()
    }
    fn tags(&self) -> Result<Vec<Tag>, String> {
        self.company.tags()
    }
    fn departments(&self) -> Result<Vec<String>, String> {
        self.company.departments()
    }
    fn find_memories(
        &self,
        employee: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String> {
        self.company.find_memories(employee, query, limit)
    }
    fn recall(
        &self,
        employee: &str,
        project: &str,
        module: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String> {
        self.company.recall(employee, project, module, query, limit)
    }
    fn edit_staff(&self, employee_id: &str, edit: &StaffEdit) -> Result<(), String> {
        self.company.edit_staff(employee_id, edit)
    }
    fn edit_staff_if_current(
        &self,
        employee_id: &str,
        expected: &StaffEdit,
        edit: &StaffEdit,
    ) -> Result<(), String> {
        self.company
            .edit_staff_if_current(employee_id, expected, edit)
    }
    fn set_employee_position(&self, employee_id: &str, x: f64, y: f64) -> Result<(), String> {
        self.company.set_employee_position(employee_id, x, y)
    }
    fn dismiss_employee(&self, employee_id: &str) -> Result<(), String> {
        self.company.dismiss_employee(employee_id)
    }
    fn set_department(&self, employee_id: &str, department: Option<&str>) -> Result<(), String> {
        self.company.set_department(employee_id, department)
    }
    fn add_trial(&self, edit: &StaffEdit) -> Result<String, String> {
        self.company.add_trial(edit)
    }
    fn set_root_name(&self, name: &str) -> Result<(), String> {
        self.company.set_root_name(name)
    }
    fn set_root_name_if_current(&self, expected: &str, name: &str) -> Result<(), String> {
        self.company.set_root_name_if_current(expected, name)
    }
    fn add_department(&self, name: &str, parent_id: Option<i64>) -> Result<i64, String> {
        self.company.add_department(name, parent_id)
    }
    fn edit_department(&self, id: i64, name: &str, parent_id: Option<i64>) -> Result<(), String> {
        self.company.edit_department(id, name, parent_id)
    }
    fn edit_department_if_current(
        &self,
        expected: &Department,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), String> {
        self.company
            .edit_department_if_current(expected, name, parent_id)
    }
    fn add_role(&self, id: &str, title: &str, department_id: i64) -> Result<(), String> {
        self.company.add_role(id, title, department_id)
    }
    fn edit_role(&self, id: &str, title: &str, department_id: i64) -> Result<(), String> {
        self.company.edit_role(id, title, department_id)
    }
    fn edit_role_if_current(
        &self,
        expected: &RoleInfo,
        title: &str,
        department_id: i64,
    ) -> Result<(), String> {
        self.company
            .edit_role_if_current(expected, title, department_id)
    }
    fn create_tag(&self, name: &str, description: &str) -> Result<i64, String> {
        self.company.create_tag(name, description)
    }
    fn edit_tag(&self, id: i64, name: &str, description: &str) -> Result<(), String> {
        self.company.edit_tag(id, name, description)
    }
    fn assign_tag(
        &self,
        employee_id: &str,
        kind: &str,
        name: &str,
        description: &str,
        evidence: Option<&str>,
    ) -> Result<(), String> {
        self.company
            .assign_tag(employee_id, kind, name, description, evidence)
    }
    fn link_employee_tag_if_current(
        &self,
        employee_id: &str,
        tag_id: i64,
        expected_name: &str,
        expected_description: &str,
        kind: &str,
        evidence: Option<&str>,
    ) -> Result<(), String> {
        self.company.link_employee_tag_if_current(
            employee_id,
            tag_id,
            expected_name,
            expected_description,
            kind,
            evidence,
        )
    }
    fn remove_tag(&self, employee_id: &str, tag_id: i64) -> Result<(), String> {
        self.company.remove_tag(employee_id, tag_id)
    }
    fn tag_uses(&self, id: i64) -> Result<Vec<pg_employee::directory::compat::TagUse>, String> {
        self.company.tag_uses(id)
    }
    fn remember(
        &self,
        employee_id: &str,
        project: &str,
        module: &str,
        summary: &str,
        evidence: &str,
    ) -> Result<i64, String> {
        self.company
            .remember(employee_id, project, module, summary, evidence)
    }
    fn verify_memory(&self, employee_id: &str, id: i64) -> Result<(), String> {
        self.company.verify_memory(employee_id, id)
    }
    fn supersede_memory(&self, employee_id: &str, old_id: i64, new_id: i64) -> Result<(), String> {
        self.company.supersede_memory(employee_id, old_id, new_id)
    }
    fn forget_memory(&self, employee_id: &str, id: i64) -> Result<(), String> {
        self.company.forget_memory(employee_id, id)
    }
    fn archive_project(&self, project: &str) -> Result<usize, String> {
        self.company.archive_project(project)
    }
    fn restore_project(&self, project: &str) -> Result<usize, String> {
        self.company.restore_project(project)
    }
}
