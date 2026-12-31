//! SQLite persistence for task activity (cross-process visibility and restart recovery).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pg_config::FileConfigStore;
use rusqlite::{Connection, params};

use super::task_activity::{TaskActivity, TaskActivityStatus};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_task_activity (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    status TEXT NOT NULL,
    kind TEXT NOT NULL,
    preview TEXT NOT NULL,
    at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_company_task_activity_task
    ON company_task_activity(task_id, sequence DESC);
"#;

const STORE_LIMIT: i64 = 1000;

pub(crate) fn default_db_path() -> PathBuf {
    FileConfigStore::default_directory().join("agent-company/agent_company.db")
}

pub(crate) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn open(path: &Path) -> Result<Connection, String> {
    let connection = Connection::open(path).map_err(|error| error.to_string())?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| error.to_string())?;
    Ok(connection)
}

pub(crate) fn ensure_schema(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let connection = open(path)?;
    connection
        .execute_batch(SCHEMA)
        .map_err(|error| error.to_string())
}

pub(crate) fn insert(
    path: &Path,
    task_id: &str,
    status: TaskActivityStatus,
    kind: &str,
    preview: &str,
    at: u64,
) -> Result<u64, String> {
    let task_id = task_id.trim();
    if task_id.is_empty() {
        return Err("task_id must not be empty".into());
    }
    let preview = super::task_activity::compact_preview(preview);
    let connection = open(path)?;
    connection
        .execute_batch(SCHEMA)
        .map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO company_task_activity(task_id, status, kind, preview, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                task_id,
                status.as_str(),
                kind,
                preview,
                i64::try_from(at).unwrap_or(i64::MAX)
            ],
        )
        .map_err(|error| error.to_string())?;
    let sequence = connection.last_insert_rowid().max(0) as u64;
    if sequence > STORE_LIMIT as u64 {
        let cutoff = i64::try_from(sequence.saturating_sub(STORE_LIMIT as u64)).unwrap_or(0);
        let _ = connection.execute(
            "DELETE FROM company_task_activity WHERE sequence <= ?1",
            params![cutoff],
        );
    }
    Ok(sequence)
}

fn row_to_activity(
    sequence: i64,
    task_id: String,
    status: String,
    kind: String,
    preview: String,
    at: i64,
) -> TaskActivity {
    TaskActivity {
        sequence: sequence.max(0) as u64,
        task_id,
        status: TaskActivityStatus::parse(&status).unwrap_or(TaskActivityStatus::Completed),
        kind,
        preview,
        at: at.max(0) as u64,
    }
}

pub(crate) fn latest_snapshot(path: &Path) -> Result<HashMap<String, TaskActivity>, String> {
    let connection = open(path)?;
    let mut statement = connection
        .prepare(
            "SELECT a.sequence, a.task_id, a.status, a.kind, a.preview, a.at
             FROM company_task_activity a
             INNER JOIN (
                 SELECT task_id, MAX(sequence) AS max_sequence
                 FROM company_task_activity
                 GROUP BY task_id
             ) latest
               ON a.task_id = latest.task_id
              AND a.sequence = latest.max_sequence",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    let mut snapshot = HashMap::new();
    for row in rows {
        let (sequence, task_id, status, kind, preview, at) =
            row.map_err(|error| error.to_string())?;
        snapshot.insert(
            task_id.clone(),
            row_to_activity(sequence, task_id, status, kind, preview, at),
        );
    }
    Ok(snapshot)
}

pub(crate) fn latest_for(path: &Path, task_id: &str) -> Result<Option<TaskActivity>, String> {
    let connection = open(path)?;
    let mut statement = connection
        .prepare(
            "SELECT sequence, task_id, status, kind, preview, at
             FROM company_task_activity
             WHERE task_id = ?1
             ORDER BY sequence DESC
             LIMIT 1",
        )
        .map_err(|error| error.to_string())?;
    let mut rows = statement
        .query(params![task_id.trim()])
        .map_err(|error| error.to_string())?;
    let Some(row) = rows.next().map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    Ok(Some(row_to_activity(
        row.get(0).map_err(|error| error.to_string())?,
        row.get(1).map_err(|error| error.to_string())?,
        row.get(2).map_err(|error| error.to_string())?,
        row.get(3).map_err(|error| error.to_string())?,
        row.get(4).map_err(|error| error.to_string())?,
        row.get(5).map_err(|error| error.to_string())?,
    )))
}

pub(crate) fn recent(path: &Path, limit: usize) -> Result<Vec<TaskActivity>, String> {
    let connection = open(path)?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut statement = connection
        .prepare(
            "SELECT sequence, task_id, status, kind, preview, at
             FROM company_task_activity
             ORDER BY sequence DESC
             LIMIT ?1",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    let mut activities = Vec::new();
    for row in rows {
        let (sequence, task_id, status, kind, preview, at) =
            row.map_err(|error| error.to_string())?;
        activities.push(row_to_activity(
            sequence, task_id, status, kind, preview, at,
        ));
    }
    activities.reverse();
    Ok(activities)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_insert_latest_snapshot_and_recent_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-company/agent_company.db");
        ensure_schema(&path).unwrap();
        insert(
            &path,
            "task-a",
            TaskActivityStatus::Running,
            "tool",
            "调用 x",
            10,
        )
        .unwrap();
        insert(
            &path,
            "task-b",
            TaskActivityStatus::Completed,
            "message",
            "已处理",
            20,
        )
        .unwrap();
        insert(
            &path,
            "task-a",
            TaskActivityStatus::Error,
            "tool",
            "失败",
            30,
        )
        .unwrap();

        let snapshot = latest_snapshot(&path).unwrap();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot["task-a"].preview, "失败");
        assert_eq!(snapshot["task-a"].status, TaskActivityStatus::Error);
        assert_eq!(snapshot["task-a"].at, 30);
        assert_eq!(snapshot["task-b"].preview, "已处理");

        let latest = latest_for(&path, "task-a").unwrap().unwrap();
        assert_eq!(latest.preview, "失败");
        assert!(latest_for(&path, "missing").unwrap().is_none());

        let recent = recent(&path, 2).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].preview, "已处理");
        assert_eq!(recent[1].preview, "失败");

        let reopened = latest_snapshot(&path).unwrap();
        assert_eq!(reopened, snapshot);
    }

    #[test]
    fn insert_ignores_empty_task_id_and_truncates_preview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent_company.db");
        ensure_schema(&path).unwrap();
        assert!(insert(&path, "  ", TaskActivityStatus::Running, "tool", "x", 1).is_err());
        let long = "字".repeat(400);
        insert(
            &path,
            "task-c",
            TaskActivityStatus::Running,
            "tool",
            &long,
            1,
        )
        .unwrap();
        let latest = latest_for(&path, "task-c").unwrap().unwrap();
        assert_eq!(latest.preview.chars().count(), 161);
        assert!(latest.preview.ends_with('…'));
    }
}
