//! 试用库中的员工记忆。核实和纠正由管理者显式触发，范围检查不提供身份鉴权。

use rusqlite::{Connection, TransactionBehavior};
use serde::Serialize;

use crate::company::Company;
use crate::roster::team::text;

mod search;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Memory {
    pub id: i64,
    pub employee_id: String,
    pub name: String,
    pub project: String,
    pub module: String,
    pub summary: String,
    pub evidence: String,
    pub status: String,
    pub archived: bool,
    pub created_at: i64,
    /// 替代条目删除后关联清空，旧结论仍然失效。
    pub superseded_by: Option<i64>,
}

pub(crate) fn init(db: &Connection) -> Result<(), String> {
    db.execute_batch(include_str!("memory/schema.sql"))
        .map_err(db_error)
}

fn db_error(error: rusqlite::Error) -> String {
    format!("试用库记忆操作失败，{error}")
}

fn check(value: &str, label: &str, max: usize) -> Result<(), String> {
    if !text(value) || value.chars().count() > max {
        return Err(format!(
            "{label}须为 1 到 {max} 字的单行文本，首尾不能有空格"
        ));
    }
    Ok(())
}

impl Company {
    fn change_memory<T>(
        &self,
        employee_id: &str,
        change: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut db = self.connection()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        Self::ensure_person(&tx, employee_id)?;
        let result = change(&tx)?;
        tx.commit().map_err(db_error)?;
        Ok(result)
    }

    /// 每条新提报都待核实。只有同一范围内摘要和凭证都完全相同时才拒绝重复。
    pub fn remember(
        &self,
        employee_id: &str,
        project: &str,
        module: &str,
        summary: &str,
        evidence: &str,
    ) -> Result<i64, String> {
        check(project, "项目", 128)?;
        check(module, "模块", 128)?;
        check(summary, "摘要", 512)?;
        check(evidence, "凭证", 1024)?;
        self.change_memory(employee_id, |db| {
            let archived: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM archived_projects WHERE project=?1)",
                    [project],
                    |row| row.get(0),
                )
                .map_err(db_error)?;
            if archived {
                return Err("项目已归档，请先恢复项目再提交记忆".into());
            }
            let inserted = db
                .execute(
                    "INSERT INTO memories(employee_id,project,module,summary,evidence)
                     VALUES (?1,?2,?3,?4,?5)
                     ON CONFLICT(employee_id,project,module,summary,evidence) DO NOTHING",
                    (employee_id, project, module, summary, evidence),
                )
                .map_err(db_error)?;
            if inserted == 0 {
                return Err("该员工在此项目和模块已有相同摘要和凭证，请查阅原记忆".into());
            }
            Ok(db.last_insert_rowid())
        })
    }

    pub fn verify_memory(&self, employee_id: &str, id: i64) -> Result<(), String> {
        self.change_memory(employee_id, |db| {
            let changed = db
                .execute(
                    "UPDATE memories SET status='verified'
                     WHERE employee_id=?1 AND id=?2 AND status='pending'
                       AND project NOT IN (SELECT project FROM archived_projects)",
                    (employee_id, id),
                )
                .map_err(db_error)?;
            if changed != 1 {
                return Err("未找到该员工未归档的待核实记忆".into());
            }
            Ok(())
        })
    }

    /// 新旧两条须均为当前已核实结论。在同一事务中校验范围并记录失效时间。
    pub fn supersede_memory(
        &self,
        employee_id: &str,
        old_id: i64,
        new_id: i64,
    ) -> Result<(), String> {
        if old_id == new_id {
            return Err("替代记忆与原记忆须为不同条目".into());
        }
        self.change_memory(employee_id, |db| {
            let changed = db
                .execute(
                    "UPDATE memories AS old
                     SET status='superseded', superseded_at=unixepoch(), superseded_by=?3
                     WHERE old.employee_id=?1 AND old.id=?2 AND old.status='verified'
                       AND old.project NOT IN (SELECT project FROM archived_projects)
                       AND EXISTS (
                           SELECT 1 FROM memories AS replacement
                           WHERE replacement.id=?3 AND replacement.employee_id=old.employee_id
                             AND replacement.project=old.project AND replacement.module=old.module
                             AND replacement.status='verified'
                       )",
                    (employee_id, old_id, new_id),
                )
                .map_err(db_error)?;
            if changed != 1 {
                return Err("纠正须使用本人同项目、同模块的两条已核实、未失效且未归档记忆".into());
            }
            Ok(())
        })
    }

    /// 永久删除指定员工的一条记忆。调用方须先确认编号。
    pub fn forget_memory(&self, employee_id: &str, id: i64) -> Result<(), String> {
        self.change_memory(employee_id, |db| {
            let deleted = db
                .execute(
                    "DELETE FROM memories WHERE employee_id=?1 AND id=?2",
                    (employee_id, id),
                )
                .map_err(db_error)?;
            if deleted != 1 {
                return Err("未找到该员工的指定记忆".into());
            }
            Ok(())
        })
    }

    /// 按全公司完整项目名归档。即使最后一条记忆被移除，也须显式恢复后才能提报。
    pub fn archive_project(&self, project: &str) -> Result<usize, String> {
        self.set_archive(project, true)
    }

    pub fn restore_project(&self, project: &str) -> Result<usize, String> {
        self.set_archive(project, false)
    }

    fn set_archive(&self, project: &str, archived: bool) -> Result<usize, String> {
        check(project, "项目", 128)?;
        let mut db = self.connection()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let statement = if archived {
            "INSERT INTO archived_projects(project) VALUES (?1) ON CONFLICT(project) DO NOTHING"
        } else {
            "DELETE FROM archived_projects WHERE project=?1"
        };
        let changed = tx.execute(statement, [project]).map_err(db_error)?;
        let count = if changed == 0 {
            0
        } else {
            let total: i64 = tx
                .query_row(
                    "SELECT count(*) FROM memories WHERE project=?1",
                    [project],
                    |row| row.get(0),
                )
                .map_err(db_error)?;
            usize::try_from(total).map_err(|_| "项目记忆数超出范围")?
        };
        tx.commit().map_err(db_error)?;
        Ok(count)
    }

    /// 调用方确认完整项目名后，仅永久清理其中仍处于归档状态的记忆。
    pub fn purge_archived_project(&self, project: &str) -> Result<usize, String> {
        check(project, "项目", 128)?;
        self.connection()?
            .execute(
                "DELETE FROM memories WHERE project=?1
                 AND project IN (SELECT project FROM archived_projects)",
                [project],
            )
            .map_err(db_error)
    }
}

#[cfg(test)]
mod tests;
