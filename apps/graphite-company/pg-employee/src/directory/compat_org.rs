//! Organization DTO projection and department supervisor compatibility methods.

use super::compat::{Department, DirectoryCompany, Organization, RoleInfo, StaffEdit, StaffInfo};
use super::{DirectoryError, EmployeeEdit};

fn err(error: DirectoryError) -> String {
    error.to_string()
}

fn staff_edit(edit: &crate::directory::EmployeeEdit) -> StaffEdit {
    StaffEdit {
        name: edit.name.clone(),
        direction: edit.direction.clone(),
        acting: edit.acting.clone(),
        manager_id: edit.manager_id.as_ref().map(ToString::to_string),
        role_ids: edit.role_ids.clone(),
        skills: edit.skills.clone(),
    }
}

impl DirectoryCompany {
    pub fn organization(&self) -> Result<Organization, String> {
        let snapshot = self.directory().snapshot().map_err(err)?;
        let mut departments: Vec<Department> = snapshot
            .departments
            .iter()
            .map(|item| Department {
                id: item.id,
                name: item.name.clone(),
                parent_id: item.parent_id,
                supervisor_employee_id: item
                    .supervisor_employee_id
                    .as_ref()
                    .map(ToString::to_string),
            })
            .collect();
        departments.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        let mut roles: Vec<RoleInfo> = snapshot
            .departments
            .iter()
            .flat_map(|department| department.roles.iter())
            .map(|item| RoleInfo {
                id: item.id.clone(),
                title: item.title.clone(),
                department_id: item.department_id,
            })
            .collect();
        roles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Organization {
            root: snapshot.meta.root.clone(),
            departments,
            roles,
            staff: snapshot
                .visible_employees()
                .map(|node| StaffInfo {
                    employee_id: node.employee_id.to_string(),
                    display_number: if node.profile.display_number.is_empty() {
                        node.employee_id.to_string()
                    } else {
                        node.profile.display_number.clone()
                    },
                    edit: staff_edit(&EmployeeEdit::from_profile(&node.profile)),
                })
                .collect(),
        })
    }

    pub fn set_department_supervisor(
        &self,
        department_id: i64,
        supervisor: Option<&str>,
    ) -> Result<(), String> {
        self.directory()
            .set_department_supervisor(department_id, supervisor)
            .map_err(err)
    }
}
