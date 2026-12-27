//! Unified atomic employee profile update wrapper.

use graphite_company_model::{DepartmentRef, EmployeeId};

use super::EmployeeEdit;
use super::compat::{DirectoryCompany, Profile, StaffEdit};

fn parse_id(value: &str) -> Result<EmployeeId, String> {
    EmployeeId::parse(value).map_err(|_| "工号须为 GH- 加四位数字".to_owned())
}

fn err(error: super::DirectoryError) -> String {
    error.to_string()
}

impl DirectoryCompany {
    pub fn update_profile(
        &self,
        employee_id: &str,
        expected: &StaffEdit,
        edit: &StaffEdit,
        display_number: Option<&str>,
        department: Option<Option<&str>>,
    ) -> Result<Profile, String> {
        let id = parse_id(employee_id)?;
        let convert = |value: &StaffEdit| -> Result<EmployeeEdit, String> {
            Ok(EmployeeEdit {
                name: value.name.clone(),
                direction: value.direction.clone(),
                acting: value.acting.clone(),
                manager_id: value.manager_id.as_deref().map(parse_id).transpose()?,
                role_ids: value.role_ids.clone(),
                skills: value.skills.clone(),
            })
        };
        let expected_edit = convert(expected)?;
        let edit = convert(edit)?;
        let department = department
            .map(|name| {
                let Some(name) = name else {
                    return Ok(None);
                };
                let snapshot = self.directory().snapshot().map_err(err)?;
                let found = snapshot
                    .meta
                    .departments
                    .iter()
                    .find(|item| item.name == name)
                    .map(|item| DepartmentRef {
                        id: item.id,
                        name: item.name.clone(),
                    });
                found
                    .map(Some)
                    .ok_or_else(|| "部门不存在，请使用部门列表中的完整名称或清空归属".to_owned())
            })
            .transpose()?;
        self.directory()
            .update_profile(&id, Some(&expected_edit), &edit, display_number, department)
            .map_err(err)?;
        self.profile(employee_id, false)
    }
}
