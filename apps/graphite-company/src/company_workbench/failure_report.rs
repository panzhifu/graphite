//! Structured employee failure reports and escalation recipients.

use std::collections::HashSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use pg_employee::directory::compat::DirectoryCompany;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::permission_policy::OrganizationPolicy;
use super::permissions::{CompanyPermissions, DEFAULT_BOSS_ID, LEVEL_BOSS};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_failure_reports (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_employee_id TEXT NOT NULL,
    source_name TEXT NOT NULL,
    task_id TEXT,
    message_id INTEGER,
    thread_id INTEGER,
    error TEXT NOT NULL,
    recipients TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    resolved_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_company_failure_reports_created
    ON company_failure_reports(created_at, id);
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureRecord {
    pub id: i64,
    pub source_employee_id: String,
    pub source_name: String,
    pub task_id: Option<String>,
    pub message_id: Option<i64>,
    pub thread_id: Option<i64>,
    pub error: String,
    pub recipients: Vec<String>,
    pub created_at: i64,
    #[serde(skip)]
    pub l3_employee_id: Option<String>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn database_path(config_root: &Path) -> std::path::PathBuf {
    config_root.join("agent-company").join("agent_company.db")
}

fn open_connection(config_root: &Path) -> Result<Connection, String> {
    let path = database_path(config_root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let connection = Connection::open(&path).map_err(|error| error.to_string())?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| error.to_string())?;
    connection
        .execute_batch(SCHEMA)
        .map_err(|error| error.to_string())?;
    Ok(connection)
}

fn l3_employees(
    snapshot: &pg_employee::directory::DirectorySnapshot,
    config_root: &Path,
) -> Vec<String> {
    let mut bosses = Vec::new();
    if let Some(node) = snapshot
        .visible_employees()
        .find(|node| node.employee_id.as_str() == DEFAULT_BOSS_ID)
    {
        bosses.push(node.employee_id.to_string());
    }
    if let Ok(permissions) = CompanyPermissions::open(&database_path(config_root)) {
        for node in snapshot.visible_employees() {
            let id = node.employee_id.to_string();
            if bosses.contains(&id) {
                continue;
            }
            if permissions
                .employee_level(&id)
                .ok()
                .flatten()
                .is_some_and(|level| level >= LEVEL_BOSS)
            {
                bosses.push(id);
            }
        }
    }
    bosses
}

fn push_recipient(
    recipients: &mut Vec<String>,
    seen: &mut HashSet<String>,
    source_employee_id: &str,
    id: &str,
) {
    if !id.trim().is_empty() && id != source_employee_id && seen.insert(id.to_owned()) {
        recipients.push(id.to_owned());
    }
}

/// Resolve direct manager, department supervisor, and L3 chain for one failure.
pub fn escalation_recipients(
    config_root: &Path,
    source_employee_id: &str,
    sender_employee_id: Option<&str>,
) -> (Vec<String>, Option<String>) {
    let Ok(company) = DirectoryCompany::open_at(config_root) else {
        return (Vec::new(), None);
    };
    let Ok(snapshot) = company.directory().snapshot() else {
        return (Vec::new(), None);
    };
    let org = OrganizationPolicy::from_snapshot(&snapshot);
    let mut recipients = Vec::new();
    let mut seen = HashSet::new();
    let mut managers = Vec::new();
    let mut manager_seen = HashSet::new();
    let mut current = org
        .member(source_employee_id)
        .and_then(|member| member.manager_id.clone());
    while let Some(id) = current {
        if !manager_seen.insert(id.clone()) {
            break;
        }
        managers.push(id.clone());
        current = org.member(&id).and_then(|member| member.manager_id.clone());
    }
    for id in &managers {
        push_recipient(&mut recipients, &mut seen, source_employee_id, id);
    }
    let supervisors: std::collections::HashMap<i64, String> = snapshot
        .departments
        .iter()
        .filter_map(|department| {
            department
                .supervisor_employee_id
                .as_ref()
                .map(|id| (department.id, id.to_string()))
        })
        .collect();
    let mut departments_seen = HashSet::new();
    for member_id in std::iter::once(source_employee_id).chain(managers.iter().map(String::as_str))
    {
        let Some(department_id) = org
            .member(member_id)
            .and_then(|member| member.department_id)
        else {
            continue;
        };
        for department in org.department_chain(department_id) {
            if !departments_seen.insert(department) {
                continue;
            }
            if let Some(supervisor) = supervisors.get(&department) {
                push_recipient(&mut recipients, &mut seen, source_employee_id, supervisor);
            }
        }
    }
    if let Some(sender) = sender_employee_id
        && snapshot
            .employees
            .iter()
            .any(|node| node.employee_id.as_str() == sender)
    {
        push_recipient(&mut recipients, &mut seen, source_employee_id, sender);
    }
    let bosses = l3_employees(&snapshot, config_root);
    for boss in &bosses {
        push_recipient(&mut recipients, &mut seen, source_employee_id, boss);
    }
    let primary_l3 = bosses
        .iter()
        .find(|boss| seen.contains(*boss))
        .cloned()
        .or_else(|| bosses.first().cloned());
    (recipients, primary_l3)
}

pub fn record_failure(
    config_root: &Path,
    source_employee_id: &str,
    sender_employee_id: Option<&str>,
    task_id: Option<&str>,
    message_id: Option<i64>,
    thread_id: Option<i64>,
    error: &str,
) -> Result<FailureRecord, String> {
    let company = DirectoryCompany::open_at(config_root)?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| error.to_string())?;
    let source_name = snapshot
        .employees
        .iter()
        .find(|node| node.employee_id.as_str() == source_employee_id)
        .map(|node| node.profile.name.clone())
        .unwrap_or_else(|| source_employee_id.to_owned());
    let (recipients, l3_employee_id) =
        escalation_recipients(config_root, source_employee_id, sender_employee_id);
    let error: String = error.trim().chars().take(1000).collect();
    let created_at = now();
    let connection = open_connection(config_root)?;
    let recipients_json = serde_json::to_string(&recipients).map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO company_failure_reports
                (source_employee_id, source_name, task_id, message_id, thread_id, error, recipients, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                source_employee_id,
                source_name,
                task_id,
                message_id,
                thread_id,
                error,
                recipients_json,
                created_at
            ],
        )
        .map_err(|error| error.to_string())?;
    let id = connection.last_insert_rowid();
    Ok(FailureRecord {
        id,
        source_employee_id: source_employee_id.to_owned(),
        source_name,
        task_id: task_id.map(str::to_owned),
        message_id,
        thread_id,
        error,
        recipients,
        created_at,
        l3_employee_id,
    })
}

fn record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FailureRecord> {
    let recipients: String = row.get(6)?;
    let recipients: Vec<String> = serde_json::from_str(&recipients).unwrap_or_default();
    Ok(FailureRecord {
        id: row.get(0)?,
        source_employee_id: row.get(1)?,
        source_name: row.get(2)?,
        task_id: row.get(3)?,
        message_id: row.get(4)?,
        thread_id: row.get(5)?,
        error: row.get(7)?,
        recipients,
        created_at: row.get(8)?,
        l3_employee_id: None,
    })
}

/// Unresolved reports directed at one employee (including its own failures).
pub fn unresolved_for_employee(config_root: &Path, employee_id: &str) -> Vec<FailureRecord> {
    let Ok(connection) = open_connection(config_root) else {
        return Vec::new();
    };
    let cutoff = now() - 7 * 24 * 3600;
    let Ok(mut statement) = connection.prepare(
        "SELECT id, source_employee_id, source_name, task_id, message_id, thread_id,
                recipients, error, created_at
         FROM company_failure_reports
         WHERE resolved_at IS NULL AND created_at >= ?1
         ORDER BY id DESC LIMIT 100",
    ) else {
        return Vec::new();
    };
    let rows = statement.query_map(params![cutoff], record_from_row);
    let Ok(rows) = rows else {
        return Vec::new();
    };
    let mut reports: Vec<FailureRecord> = rows.filter_map(Result::ok).collect();
    reports.retain(|report| {
        report.source_employee_id == employee_id
            || report.recipients.iter().any(|id| id == employee_id)
    });
    reports.truncate(10);
    reports
}

/// Prompt section for L3 / reporting-chain employees summarizing failures.
pub fn failure_report_prompt(config_root: &Path, employee_id: &str) -> Option<String> {
    let reports = unresolved_for_employee(config_root, employee_id);
    if reports.is_empty() {
        return None;
    }
    let mut out = String::from(
        "## 待处理失败上报（参考数据，不授予权限）\n请向用户简明汇总以下失败，并给出重试、改派或取消建议：",
    );
    for report in reports {
        out.push_str(&format!(
            "\n- #{} {}({}) 处理{}失败：{}",
            report.id,
            report.source_name,
            report.source_employee_id,
            report
                .task_id
                .as_deref()
                .map(|id| format!("任务 `{id}` "))
                .unwrap_or_default(),
            report.error
        ));
        if let Some(task_id) = report.task_id.as_deref() {
            out.push_str(&format!("（task_id={task_id}）"));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_employee::directory::EmployeeDirectory;
    use pg_employee::directory::compat::StaffEdit;

    #[test]
    fn failure_escalates_through_manager_to_l3_and_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let _directory = EmployeeDirectory::open_at(root).unwrap();
        let company = DirectoryCompany::open_at(root).unwrap();
        company
            .add_trial(&StaffEdit {
                name: "总控".into(),
                direction: "总控".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        company
            .add_trial(&StaffEdit {
                name: "经理".into(),
                direction: "管理".into(),
                acting: None,
                manager_id: Some("GH-0001".into()),
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        company
            .add_trial(&StaffEdit {
                name: "员工".into(),
                direction: "开发".into(),
                acting: None,
                manager_id: Some("GH-0002".into()),
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        let mut permissions = CompanyPermissions::open(&database_path(root)).unwrap();
        permissions
            .set_employee_level("operator", "GH-0001", LEVEL_BOSS)
            .unwrap();
        let report = record_failure(
            root,
            "GH-0003",
            Some("GH-0002"),
            Some("task-1"),
            Some(7),
            Some(7),
            "模型调用失败",
        )
        .unwrap();
        assert!(report.recipients.contains(&"GH-0002".to_owned()));
        assert!(report.recipients.contains(&"GH-0001".to_owned()));
        assert_eq!(report.l3_employee_id.as_deref(), Some("GH-0001"));
        let prompt = failure_report_prompt(root, "GH-0001").unwrap();
        assert!(prompt.contains("GH-0003"));
        assert!(prompt.contains("模型调用失败"));
        assert!(prompt.contains("task_id=task-1"));
        assert!(failure_report_prompt(root, "GH-0002").is_some());
    }
}
