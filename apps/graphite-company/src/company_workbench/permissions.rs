//! Company-internal employee permission levels, capability overrides,
//! department supervisors and audit records stored in `agent_company.db`.

use std::{
    collections::BTreeSet,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use graphite_company_model::EmployeeId;
use pg_error::{AppError, AppResult, ErrorCode};
use pg_tool_api::ToolCapability;
use rusqlite::{Connection, OptionalExtension, params};

use crate::company_workbench::sqlite::error::sqlite;

pub const LEVEL_EMPLOYEE: u32 = 1;
pub const LEVEL_DEPARTMENT_HEAD: u32 = 2;
pub const LEVEL_BOSS: u32 = 3;
pub const DEFAULT_LEVEL: u32 = LEVEL_EMPLOYEE;

/// Stable capability atoms used by company tools and profiles.
pub mod capabilities {
    pub const TASK_READ: &str = "company.task.read";
    pub const TASK_UPDATE_OWN: &str = "company.task.update_own";
    pub const TASK_PROPOSE_OWN: &str = "company.task.propose_own";
    pub const TASK_CREATE: &str = "company.task.create";
    pub const TASK_ASSIGN: &str = "company.task.assign";
    pub const TASK_REVIEW: &str = "company.task.review";
    pub const TASK_CANCEL: &str = "company.task.cancel";
    pub const DOCUMENT_READ: &str = "company.document.read";
    pub const DOCUMENT_CREATE: &str = "company.document.create";
    pub const DOCUMENT_UPDATE: &str = "company.document.update";
    pub const DOCUMENT_DELETE: &str = "company.document.delete";
    pub const AVATAR_EDIT_SELF: &str = "company.avatar.edit_self";
    pub const AVATAR_EDIT_OTHER: &str = "company.avatar.edit_other";
    pub const MEMORY_READ: &str = "company.memory.read";
    pub const MEMORY_PROPOSE: &str = "company.memory.propose";
    pub const MEMORY_VERIFY: &str = "company.memory.verify";
    pub const MEMORY_SUPERSEDE: &str = "company.memory.supersede";
    pub const MEMORY_DISABLE: &str = "company.memory.disable";
    pub const MEMORY_FORGET: &str = "company.memory.forget";
    pub const MEMORY_ARCHIVE: &str = "company.memory.archive";
    pub const MEMBER_READ: &str = "company.member.read";
    pub const MEMBER_READ_DEPARTMENT: &str = "company.member.read_department";
    pub const MEMBER_MANAGE: &str = "company.member.manage";
    pub const MESSAGE_READ: &str = "company.message.read";
    pub const MESSAGE_SEND: &str = "company.message.send";
    pub const MESSAGE_BROADCAST_DEPARTMENT: &str = "company.message.broadcast_department";
    pub const PERMISSION_GRANT: &str = "company.permission.grant";
    pub const PERMISSION_REVOKE: &str = "company.permission.revoke";
    pub const PERMISSION_GRANT_DEPARTMENT: &str = "company.permission.grant_department";
    pub const PERMISSION_REVOKE_DEPARTMENT: &str = "company.permission.revoke_department";
    pub const DEVELOPER_PI: &str = "developer.pi";
    pub const DEVELOPER_WORKTREE: &str = "developer.worktree";
    pub const CANVAS_READ: &str = "canvas.read";
    pub const CANVAS_WRITE: &str = "canvas.write";
    pub const WORKFLOW_RUN: &str = "workflow.run";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionLevel {
    pub level: u32,
    pub name: String,
    pub capabilities: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverrideEffect {
    Grant,
    Revoke,
}

impl OverrideEffect {
    fn as_str(self) -> &'static str {
        match self {
            Self::Grant => "grant",
            Self::Revoke => "revoke",
        }
    }

    fn parse(value: &str) -> AppResult<Self> {
        match value {
            "grant" => Ok(Self::Grant),
            "revoke" => Ok(Self::Revoke),
            other => Err(invalid(format!("未知的权限覆盖类型：{other}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionOverride {
    pub capability: String,
    pub effect: OverrideEffect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepartmentSettings {
    pub department_id: i64,
    pub supervisor_employee_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub id: i64,
    pub actor: String,
    pub target: String,
    pub action: String,
    pub capability: Option<String>,
    pub detail: Option<String>,
    pub created_at: i64,
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message.into())
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn parse_employee_id(value: &str) -> AppResult<String> {
    EmployeeId::parse(value.trim())
        .map(|id| id.to_string())
        .map_err(|_| invalid(format!("无效的员工工号：{value}")))
}

fn parse_capability(value: &str) -> AppResult<String> {
    ToolCapability::parse(value.trim())
        .map(|capability| capability.to_string())
        .map_err(|error| invalid(error.to_string()))
}

fn encode_capabilities(capabilities: &BTreeSet<String>) -> AppResult<String> {
    serde_json::to_string(&capabilities.iter().collect::<Vec<_>>())
        .map_err(|error| invalid(format!("无法编码能力集合：{error}")))
}

fn decode_capabilities(text: &str) -> AppResult<BTreeSet<String>> {
    let values: Vec<String> = serde_json::from_str(text)
        .map_err(|error| invalid(format!("权限等级能力集合无效：{error}")))?;
    Ok(values.into_iter().collect())
}

fn default_level_specs() -> Vec<(u32, &'static str, BTreeSet<String>)> {
    use capabilities::*;
    let l1: BTreeSet<String> = [
        MEMBER_READ,
        MEMORY_READ,
        MEMORY_PROPOSE,
        MESSAGE_READ,
        MESSAGE_SEND,
        TASK_READ,
        TASK_UPDATE_OWN,
        TASK_PROPOSE_OWN,
        DOCUMENT_READ,
        DOCUMENT_CREATE,
        DOCUMENT_UPDATE,
        AVATAR_EDIT_SELF,
        CANVAS_READ,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let mut l2 = l1.clone();
    l2.extend(
        [
            TASK_CREATE,
            TASK_ASSIGN,
            TASK_REVIEW,
            TASK_CANCEL,
            DOCUMENT_DELETE,
            MEMBER_READ_DEPARTMENT,
            MESSAGE_BROADCAST_DEPARTMENT,
            PERMISSION_GRANT_DEPARTMENT,
            PERMISSION_REVOKE_DEPARTMENT,
            MEMORY_VERIFY,
            MEMORY_SUPERSEDE,
            MEMORY_DISABLE,
            MEMORY_FORGET,
        ]
        .into_iter()
        .map(str::to_owned),
    );
    let mut l3 = l2.clone();
    l3.extend(
        [
            MEMBER_MANAGE,
            AVATAR_EDIT_OTHER,
            PERMISSION_GRANT,
            PERMISSION_REVOKE,
            DEVELOPER_PI,
            DEVELOPER_WORKTREE,
            CANVAS_WRITE,
            WORKFLOW_RUN,
            MEMORY_ARCHIVE,
        ]
        .into_iter()
        .map(str::to_owned),
    );
    vec![
        (LEVEL_EMPLOYEE, "员工", l1),
        (LEVEL_DEPARTMENT_HEAD, "部门总管", l2),
        (LEVEL_BOSS, "总智能体", l3),
    ]
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_permission_levels (
    level INTEGER PRIMARY KEY CHECK(level > 0),
    name TEXT NOT NULL,
    capabilities_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS company_employee_levels (
    employee_id TEXT PRIMARY KEY,
    level INTEGER NOT NULL REFERENCES company_permission_levels(level) ON UPDATE CASCADE
);
CREATE TABLE IF NOT EXISTS company_permission_grants (
    employee_id TEXT NOT NULL,
    capability TEXT NOT NULL,
    effect TEXT NOT NULL CHECK(effect IN ('grant', 'revoke')),
    granted_by TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(employee_id, capability)
);
CREATE TABLE IF NOT EXISTS company_department_settings (
    department_id INTEGER PRIMARY KEY CHECK(department_id > 0),
    supervisor_employee_id TEXT
);
CREATE TABLE IF NOT EXISTS company_permission_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    actor TEXT NOT NULL,
    target TEXT NOT NULL,
    action TEXT NOT NULL,
    capability TEXT,
    detail TEXT,
    created_at INTEGER NOT NULL
);
"#;

/// SQLite-backed permission store for one company.
pub struct CompanyPermissions {
    connection: Connection,
}

impl CompanyPermissions {
    pub fn open(path: &Path) -> AppResult<Self> {
        let connection =
            Connection::open(path).map_err(|error| sqlite("opening company permissions", error))?;
        Self::from_connection(connection)
    }

    pub fn in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory()
            .map_err(|error| sqlite("opening in-memory company permissions", error))?;
        Self::from_connection(connection)
    }

    pub fn from_connection(connection: Connection) -> AppResult<Self> {
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(|error| sqlite("configuring company permissions", error))?;
        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| sqlite("configuring company permissions", error))?;
        connection
            .execute_batch(SCHEMA)
            .map_err(|error| sqlite("initializing company permission schema", error))?;
        let mut store = Self { connection };
        store.seed_defaults()?;
        Ok(store)
    }

    fn seed_defaults(&mut self) -> AppResult<()> {
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting permission seed", error))?;
        for (level, name, caps) in default_level_specs() {
            let json = encode_capabilities(&caps)?;
            tx.execute(
                "INSERT INTO company_permission_levels(level, name, capabilities_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(level) DO UPDATE SET
                     capabilities_json = excluded.capabilities_json",
                params![level, name, json],
            )
            .map_err(|error| sqlite("seeding permission level", error))?;
        }
        tx.commit()
            .map_err(|error| sqlite("committing permission seed", error))?;
        Ok(())
    }

    pub fn levels(&self) -> AppResult<Vec<PermissionLevel>> {
        let mut statement = self
            .connection
            .prepare("SELECT level, name, capabilities_json FROM company_permission_levels ORDER BY level")
            .map_err(|error| sqlite("listing permission levels", error))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|error| sqlite("reading permission levels", error))?;
        let mut levels = Vec::new();
        for row in rows {
            let (level, name, json) =
                row.map_err(|error| sqlite("reading permission level", error))?;
            let level = u32::try_from(level).map_err(|_| invalid("无效的权限等级编号"))?;
            levels.push(PermissionLevel {
                level,
                name,
                capabilities: decode_capabilities(&json)?,
            });
        }
        Ok(levels)
    }

    pub fn level(&self, level: u32) -> AppResult<Option<PermissionLevel>> {
        let row: Option<(String, String)> = self
            .connection
            .query_row(
                "SELECT name, capabilities_json FROM company_permission_levels WHERE level = ?1",
                params![f64::from(level)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| sqlite("reading permission level", error))?;
        match row {
            Some((name, json)) => Ok(Some(PermissionLevel {
                level,
                name,
                capabilities: decode_capabilities(&json)?,
            })),
            None => Ok(None),
        }
    }

    pub fn employee_level(&self, employee_id: &str) -> AppResult<Option<u32>> {
        let id = parse_employee_id(employee_id)?;
        let level: Option<i64> = self
            .connection
            .query_row(
                "SELECT level FROM company_employee_levels WHERE employee_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| sqlite("reading employee level", error))?;
        level
            .map(|value| u32::try_from(value).map_err(|_| invalid("无效的员工权限等级")))
            .transpose()
    }

    pub fn set_employee_level(
        &mut self,
        actor: &str,
        employee_id: &str,
        level: u32,
    ) -> AppResult<()> {
        let actor = employee_id_or_operator(actor)?;
        let target = parse_employee_id(employee_id)?;
        if self.level(level)?.is_none() {
            return Err(invalid(format!("权限等级 {level} 不存在")));
        }
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting employee level update", error))?;
        tx.execute(
            "INSERT INTO company_employee_levels(employee_id, level) VALUES (?1, ?2)
             ON CONFLICT(employee_id) DO UPDATE SET level = excluded.level",
            params![target, f64::from(level)],
        )
        .map_err(|error| sqlite("updating employee level", error))?;
        audit(
            &tx,
            &actor,
            &target,
            "set_level",
            None,
            Some(&level.to_string()),
        )?;
        tx.commit()
            .map_err(|error| sqlite("committing employee level update", error))?;
        Ok(())
    }

    pub fn overrides(&self, employee_id: &str) -> AppResult<Vec<PermissionOverride>> {
        let id = parse_employee_id(employee_id)?;
        let mut statement = self
            .connection
            .prepare(
                "SELECT capability, effect FROM company_permission_grants
                 WHERE employee_id = ?1 ORDER BY capability",
            )
            .map_err(|error| sqlite("listing permission overrides", error))?;
        let rows = statement
            .query_map(params![id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| sqlite("reading permission overrides", error))?;
        let mut overrides = Vec::new();
        for row in rows {
            let (capability, effect) =
                row.map_err(|error| sqlite("reading permission override", error))?;
            overrides.push(PermissionOverride {
                capability,
                effect: OverrideEffect::parse(&effect)?,
            });
        }
        Ok(overrides)
    }

    pub fn set_override(
        &mut self,
        actor: &str,
        employee_id: &str,
        capability: &str,
        effect: OverrideEffect,
    ) -> AppResult<()> {
        let actor = employee_id_or_operator(actor)?;
        let target = parse_employee_id(employee_id)?;
        let capability = parse_capability(capability)?;
        if self.employee_level(&target)?.is_none() {
            return Err(invalid("请先设置员工权限等级，再调整能力"));
        }
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting permission override", error))?;
        tx.execute(
            "INSERT INTO company_permission_grants(employee_id, capability, effect, granted_by, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(employee_id, capability) DO UPDATE SET
                effect = excluded.effect,
                granted_by = excluded.granted_by,
                updated_at = excluded.updated_at",
            params![target, capability, effect.as_str(), actor, now()],
        )
        .map_err(|error| sqlite("updating permission override", error))?;
        audit(
            &tx,
            &actor,
            &target,
            effect.as_str(),
            Some(&capability),
            None,
        )?;
        tx.commit()
            .map_err(|error| sqlite("committing permission override", error))?;
        Ok(())
    }

    pub fn clear_override(
        &mut self,
        actor: &str,
        employee_id: &str,
        capability: &str,
    ) -> AppResult<()> {
        let actor = employee_id_or_operator(actor)?;
        let target = parse_employee_id(employee_id)?;
        let capability = parse_capability(capability)?;
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting permission override removal", error))?;
        let removed = tx
            .execute(
                "DELETE FROM company_permission_grants WHERE employee_id = ?1 AND capability = ?2",
                params![target, capability],
            )
            .map_err(|error| sqlite("removing permission override", error))?;
        if removed > 0 {
            audit(
                &tx,
                &actor,
                &target,
                "clear_override",
                Some(&capability),
                None,
            )?;
        }
        tx.commit()
            .map_err(|error| sqlite("committing permission override removal", error))?;
        Ok(())
    }

    /// Effective capabilities: level preset, then explicit grant/revoke overrides.
    pub fn effective_capabilities(&self, employee_id: &str) -> AppResult<BTreeSet<String>> {
        let id = parse_employee_id(employee_id)?;
        let level = self.employee_level(&id)?.unwrap_or(DEFAULT_LEVEL);
        let mut capabilities = self
            .level(level)?
            .ok_or_else(|| invalid(format!("权限等级 {level} 不存在")))?
            .capabilities;
        for entry in self.overrides(&id)? {
            match entry.effect {
                OverrideEffect::Grant => {
                    capabilities.insert(entry.capability);
                }
                OverrideEffect::Revoke => {
                    capabilities.remove(&entry.capability);
                }
            }
        }
        Ok(capabilities)
    }

    pub fn department_settings(&self, department_id: i64) -> AppResult<Option<DepartmentSettings>> {
        if department_id <= 0 {
            return Err(invalid("部门编号须为正整数"));
        }
        let supervisor: Option<(Option<String>,)> = self
            .connection
            .query_row(
                "SELECT supervisor_employee_id FROM company_department_settings WHERE department_id = ?1",
                params![department_id],
                |row| Ok((row.get(0)?,)),
            )
            .optional()
            .map_err(|error| sqlite("reading department settings", error))?;
        Ok(
            supervisor.map(|(supervisor_employee_id,)| DepartmentSettings {
                department_id,
                supervisor_employee_id,
            }),
        )
    }

    pub fn set_department_supervisor(
        &mut self,
        actor: &str,
        department_id: i64,
        supervisor: Option<&str>,
    ) -> AppResult<()> {
        let actor = employee_id_or_operator(actor)?;
        if department_id <= 0 {
            return Err(invalid("部门编号须为正整数"));
        }
        let supervisor = supervisor.map(parse_employee_id).transpose()?;
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting department supervisor update", error))?;
        tx.execute(
            "INSERT INTO company_department_settings(department_id, supervisor_employee_id)
             VALUES (?1, ?2)
             ON CONFLICT(department_id) DO UPDATE SET
                supervisor_employee_id = excluded.supervisor_employee_id",
            params![department_id, supervisor],
        )
        .map_err(|error| sqlite("updating department supervisor", error))?;
        let target = format!("department:{department_id}");
        audit(
            &tx,
            &actor,
            &target,
            "set_supervisor",
            None,
            supervisor.as_deref(),
        )?;
        tx.commit()
            .map_err(|error| sqlite("committing department supervisor update", error))?;
        Ok(())
    }

    /// Explicit grant overrides issued by `actor` (delegation edges).
    pub fn grants_issued_by(&self, actor: &str) -> AppResult<Vec<(String, String)>> {
        let actor = parse_employee_id(actor)?;
        let mut statement = self
            .connection
            .prepare(
                "SELECT employee_id, capability FROM company_permission_grants
                 WHERE granted_by = ?1 AND effect = 'grant'
                 ORDER BY employee_id, capability",
            )
            .map_err(|error| sqlite("listing delegated grants", error))?;
        let rows = statement
            .query_map(params![actor], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| sqlite("reading delegated grants", error))?;
        let mut grants = Vec::new();
        for row in rows {
            grants.push(row.map_err(|error| sqlite("reading delegated grant", error))?);
        }
        Ok(grants)
    }

    /// Record an audit entry for company-level mutations outside the permission tables.
    pub fn record_audit(
        &mut self,
        actor: &str,
        target: &str,
        action: &str,
        capability: Option<&str>,
        detail: Option<&str>,
    ) -> AppResult<()> {
        let actor = employee_id_or_operator(actor)?;
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting audit record", error))?;
        audit(&tx, &actor, target, action, capability, detail)?;
        tx.commit()
            .map_err(|error| sqlite("committing audit record", error))
    }

    pub fn audit(&self, limit: usize) -> AppResult<Vec<AuditEntry>> {
        let limit = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, actor, target, action, capability, detail, created_at
                 FROM company_permission_audit ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|error| sqlite("listing permission audit", error))?;
        let rows = statement
            .query_map(params![limit], |row| {
                Ok(AuditEntry {
                    id: row.get(0)?,
                    actor: row.get(1)?,
                    target: row.get(2)?,
                    action: row.get(3)?,
                    capability: row.get(4)?,
                    detail: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })
            .map_err(|error| sqlite("reading permission audit", error))?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row.map_err(|error| sqlite("reading permission audit entry", error))?);
        }
        Ok(entries)
    }
}

fn employee_id_or_operator(value: &str) -> AppResult<String> {
    let value = value.trim();
    if value == "operator" || EmployeeId::parse(value).is_ok() {
        Ok(value.to_owned())
    } else {
        Err(invalid(format!("无效的操作者身份：{value}")))
    }
}

fn audit(
    tx: &rusqlite::Transaction<'_>,
    actor: &str,
    target: &str,
    action: &str,
    capability: Option<&str>,
    detail: Option<&str>,
) -> AppResult<()> {
    tx.execute(
        "INSERT INTO company_permission_audit(actor, target, action, capability, detail, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![actor, target, action, capability, detail, now()],
    )
    .map_err(|error| sqlite("recording permission audit", error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_three_cumulative_levels() {
        let store = CompanyPermissions::in_memory().unwrap();
        let levels = store.levels().unwrap();
        assert_eq!(levels.len(), 3);
        assert_eq!(levels[0].name, "员工");
        assert_eq!(levels[1].name, "部门总管");
        assert_eq!(levels[2].name, "总智能体");
        assert!(levels[0].capabilities.is_subset(&levels[1].capabilities));
        assert!(levels[1].capabilities.is_subset(&levels[2].capabilities));
        assert!(levels[2].capabilities.contains(capabilities::DEVELOPER_PI));
        assert_eq!(
            store.effective_capabilities("GH-0001").unwrap(),
            levels[0].capabilities
        );
    }

    #[test]
    fn level_and_overrides_control_effective_capabilities() {
        let mut store = CompanyPermissions::in_memory().unwrap();
        store
            .set_employee_level("operator", "GH-0002", LEVEL_DEPARTMENT_HEAD)
            .unwrap();
        assert_eq!(store.employee_level("GH-0002").unwrap(), Some(2));
        assert!(
            store
                .effective_capabilities("GH-0002")
                .unwrap()
                .contains(capabilities::TASK_ASSIGN)
        );
        store
            .set_override(
                "operator",
                "GH-0002",
                capabilities::DEVELOPER_PI,
                OverrideEffect::Grant,
            )
            .unwrap();
        store
            .set_override(
                "operator",
                "GH-0002",
                capabilities::TASK_ASSIGN,
                OverrideEffect::Revoke,
            )
            .unwrap();
        let effective = store.effective_capabilities("GH-0002").unwrap();
        assert!(effective.contains(capabilities::DEVELOPER_PI));
        assert!(!effective.contains(capabilities::TASK_ASSIGN));
        store
            .clear_override("operator", "GH-0002", capabilities::DEVELOPER_PI)
            .unwrap();
        assert!(
            !store
                .effective_capabilities("GH-0002")
                .unwrap()
                .contains(capabilities::DEVELOPER_PI)
        );
    }

    #[test]
    fn validates_ids_levels_and_capabilities() {
        let mut store = CompanyPermissions::in_memory().unwrap();
        assert!(store.set_employee_level("operator", "GH-0002", 99).is_err());
        assert!(
            store
                .set_employee_level("operator", "not-an-id", 1)
                .is_err()
        );
        store.set_employee_level("operator", "GH-0002", 1).unwrap();
        assert!(
            store
                .set_override(
                    "operator",
                    "GH-0002",
                    "Bad Capability",
                    OverrideEffect::Grant
                )
                .is_err()
        );
        assert!(
            store
                .set_override(
                    "operator",
                    "GH-0003",
                    capabilities::TASK_READ,
                    OverrideEffect::Grant
                )
                .is_err()
        );
    }

    #[test]
    fn department_supervisor_and_audit_persist() {
        let mut store = CompanyPermissions::in_memory().unwrap();
        store
            .set_department_supervisor("operator", 7, Some("GH-0002"))
            .unwrap();
        assert_eq!(
            store
                .department_settings(7)
                .unwrap()
                .unwrap()
                .supervisor_employee_id
                .as_deref(),
            Some("GH-0002")
        );
        store
            .set_department_supervisor("operator", 7, None)
            .unwrap();
        assert_eq!(
            store
                .department_settings(7)
                .unwrap()
                .unwrap()
                .supervisor_employee_id,
            None
        );
        let entries = store.audit(10).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].action, "set_supervisor");
        assert_eq!(entries[0].target, "department:7");
    }
}
