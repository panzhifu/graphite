//! 与正式名册隔离的公司试用库。路径可跨线程共享，连接按操作创建。
mod database;
mod import;
mod organization;
mod profiles;
mod staff;
mod tags;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::Serialize;

use crate::roster;
pub use tags::{TagTarget, TagUse};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Department {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RoleInfo {
    pub id: String,
    pub title: String,
    pub department_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StaffEdit {
    pub name: String,
    pub direction: String,
    pub acting: Option<String>,
    pub manager_id: Option<String>,
    pub role_ids: Vec<String>,
    pub skills: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StaffInfo {
    pub employee_id: String,
    pub edit: StaffEdit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Organization {
    pub root: String,
    pub departments: Vec<Department>,
    pub roles: Vec<RoleInfo>,
    pub staff: Vec<StaffInfo>,
}

#[derive(Clone, Debug)]
pub struct Company {
    home: PathBuf,
    path: PathBuf,
    home_key: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Profile {
    pub employee_id: String,
    pub name: String,
    pub direction: String,
    pub status: String,
    pub reports_to: String,
    pub department: Option<String>,
    pub acting: Option<String>,
    pub skills: Vec<String>,
    pub tags: Vec<Tag>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Tag {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub description: String,
    /// 词典没有个人凭证，只有员工档案中的关联可以携带凭证。
    pub evidence: Option<String>,
}

impl Company {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn ensure_person(conn: &Connection, id: &str) -> Result<(), String> {
        if !roster::team::valid_id(id) {
            return Err("工号须为 GH- 加四位数字".into());
        }
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM employees WHERE id=?1 AND status IN ('trial','active'))",
            [id], |row| row.get(0),
        ).map_err(db_error)?;
        if !exists {
            return Err(format!("试用库中没有在职员工 {id}"));
        }
        Ok(())
    }
}

fn db_error(error: rusqlite::Error) -> String {
    format!("公司试用库操作失败，{error}")
}

fn field(value: &str, label: &str, limit: usize) -> Result<(), String> {
    if !roster::team::text(value) || value.chars().count() > limit {
        return Err(format!(
            "{label}须为 1 到 {limit} 字的单行文本，首尾不能有空格"
        ));
    }
    Ok(())
}
