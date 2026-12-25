//! Real roster adapter for [`RosterLookup`] and [`ReviewerAuthority`].
//!
//! Reads a `team.toml` in the same format as `D:\Graphite-Home\organization\team.toml`:
//! `[[roles]]` maps a role id to a department, `[[employees]]` lists stable
//! employee ids, and `[[appointments]]` links an employee to a role with a
//! status (`active` or `trial`). Departments are identified by the role's
//! `department` string, matching the design's `DepartmentId` values used by
//! the vertical slice (e.g. `"工程研发部"`).
//!
//! Trust rules: unknown employees/departments and `departed` or ended
//! appointments always return false; only appointments with status `active` or
//! `trial` for one of the four department lead roles (`product-project`,
//! `engineering`, `quality-assurance`, `org-development`) confer department
//! supervisor authority for that role's department. God is recognized solely
//! through [`EmployeeId::is_god`]. Secrets and user data are never read or
//! stored — the adapter parses only the roster TOML text supplied by the host.

use std::collections::BTreeSet;
use std::path::Path;

use pg_error::{AppError, AppResult, ErrorCode};
use serde::Deserialize;

use super::host::{RosterLookup, RosterReviewerAuthority};
use super::model::{DepartmentId, EmployeeId, ReviewAuthorization, ReviewerAuthority};

#[derive(Debug, Deserialize)]
struct RosterFile {
    #[serde(default)]
    roles: Vec<Role>,
    #[serde(default)]
    employees: Vec<Employee>,
    #[serde(default)]
    appointments: Vec<Appointment>,
}

#[derive(Debug, Deserialize)]
struct Role {
    id: String,
    department: String,
}

#[derive(Debug, Deserialize)]
struct Employee {
    id: String,
}

#[derive(Debug, Deserialize)]
struct Appointment {
    employee_id: String,
    role: String,
    status: String,
    #[serde(default)]
    end_date: Option<toml::value::Datetime>,
}

/// Parsed, read-only roster used to verify reviewer identities.
#[derive(Debug, Clone, Default)]
pub struct TomlRoster {
    employees: BTreeSet<String>,
    supervisors: BTreeSet<(String, String)>,
}

impl TomlRoster {
    /// Parse roster TOML text. A malformed roster is an error, never an
    /// implicit "everyone is allowed" fallback.
    pub fn from_toml(text: &str) -> AppResult<Self> {
        let file: RosterFile = toml::from_str(text).map_err(|e| {
            AppError::new(ErrorCode::InvalidFile, "invalid company roster TOML").with_source(e)
        })?;
        let mut employees = BTreeSet::new();
        for employee in file.employees {
            employees.insert(employee.id);
        }
        let mut departments_by_role: BTreeSet<(String, String)> = BTreeSet::new();
        for role in file.roles {
            departments_by_role.insert((role.id, role.department));
        }
        let mut supervisors = BTreeSet::new();
        for appointment in file.appointments {
            if appointment.end_date.is_some()
                || !matches!(appointment.status.as_str(), "active" | "trial")
            {
                continue;
            }
            if !employees.contains(&appointment.employee_id) {
                continue;
            }
            let role = match appointment.role.as_str() {
                "product-project" | "engineering" | "quality-assurance" | "org-development" => {
                    appointment.role.as_str()
                }
                _ => continue,
            };
            for (role_id, department) in &departments_by_role {
                if role_id == role {
                    supervisors.insert((appointment.employee_id.clone(), department.clone()));
                }
            }
        }
        Ok(Self {
            employees,
            supervisors,
        })
    }

    /// Read a roster file from disk. Callers pass the path explicitly; no
    /// machine-specific default path is embedded in the library.
    pub fn from_file(path: &Path) -> AppResult<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            AppError::new(ErrorCode::StorageIoError, "reading company roster file")
                .with_source(e)
                .with_field("path", path.display().to_string())
        })?;
        Self::from_toml(&text)
    }

    pub fn is_employee(&self, employee_id: &EmployeeId) -> bool {
        self.employees.contains(employee_id.as_str())
    }

    pub fn is_department_supervisor_of(
        &self,
        employee_id: &EmployeeId,
        department_id: &DepartmentId,
    ) -> bool {
        self.supervisors.contains(&(
            employee_id.as_str().to_owned(),
            department_id.as_str().to_owned(),
        ))
    }
}

impl RosterLookup for TomlRoster {
    fn is_department_supervisor(
        &self,
        employee_id: &EmployeeId,
        department_id: &DepartmentId,
    ) -> bool {
        self.is_department_supervisor_of(employee_id, department_id)
    }

    fn is_god(&self, employee_id: &EmployeeId) -> bool {
        employee_id.is_god()
    }
}

/// Convenience constructor for the trusted authority backed by a TOML roster.
pub fn roster_authority(roster: TomlRoster) -> RosterReviewerAuthority<TomlRoster> {
    RosterReviewerAuthority::new(roster)
}

/// Verify that a reviewer id is backed by the roster before minting.
///
/// `RosterReviewerAuthority` already enforces God vs department supervisor;
/// this helper is for hosts that want to check membership independently.
pub fn verify_reviewer(
    roster: &TomlRoster,
    reviewer_id: &EmployeeId,
    task_department: Option<&DepartmentId>,
) -> AppResult<ReviewAuthorization> {
    if !reviewer_id.is_god() && !roster.is_employee(reviewer_id) {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "reviewer is not in the company roster",
        )
        .with_field("reviewer_id", reviewer_id.to_string()));
    }
    roster_authority(roster.clone()).authorize(reviewer_id, task_department)
}

/// All known department names for a roster (useful when creating tasks).
pub fn departments(roster: &TomlRoster) -> Vec<DepartmentId> {
    roster
        .supervisors
        .iter()
        .map(|(_, department)| department.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|name| DepartmentId::new(name).ok())
        .collect()
}

/// Check whether the roster grants God-level review to an id.
pub fn is_god_reviewer(roster: &TomlRoster, employee_id: &EmployeeId) -> bool {
    RosterLookup::is_god(roster, employee_id)
}
