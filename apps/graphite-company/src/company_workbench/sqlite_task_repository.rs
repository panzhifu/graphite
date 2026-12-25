//! SQLite-backed [`TaskRepository`] for the company workbench.
//!
//! Lives in `graphite-company` (not `pg-storage`) because the stored aggregate is the
//! workbench's own `Task` type and `TaskRepository` trait; `pg-storage` owns
//! project/canvas persistence only. The whole `Task` is serialized as a JSON
//! document in a dedicated table with an explicit `revision` column used for
//! compare-and-swap updates in a single SQLite transaction.
//!
//! No company secrets or user data are written: only task IDs, status, pins,
//! review decisions and the employee/department IDs already carried by `Task`.

use std::path::Path;

use pg_error::{AppError, AppResult, ErrorCode};
use rusqlite::{Connection, OptionalExtension, params};

use super::ledger::{TaskRepository, conflict_error};
use super::model::TaskId;
use super::task::Task;
use crate::company_workbench::sqlite::error::sqlite;
const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_tasks (
    task_id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    payload_json TEXT NOT NULL
);
"#;

fn configure(connection: &Connection) -> AppResult<()> {
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| sqlite("configuring company task database", e))?;
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| sqlite("configuring company task database", e))?;
    connection
        .pragma_update(None, "busy_timeout", 5000)
        .map_err(|e| sqlite("configuring company task database", e))?;
    Ok(())
}

fn encode(task: &Task) -> AppResult<String> {
    serde_json::to_string(task).map_err(|e| {
        sqlite(
            "serializing company task",
            rusqlite::Error::ToSqlConversionFailure(Box::new(e)),
        )
    })
}

fn sql_revision(revision: u64) -> AppResult<i64> {
    i64::try_from(revision)
        .map_err(|_| AppError::new(ErrorCode::CommandRejected, "task revision out of range"))
}

fn decode(task_id: TaskId, revision: i64, text: &str) -> AppResult<Task> {
    let task: Task = serde_json::from_str(text).map_err(|e| {
        AppError::new(
            ErrorCode::ProjectCorrupted,
            "stored company task is corrupted",
        )
        .with_source(e)
        .with_field("task_id", task_id.to_string())
    })?;
    if task.id() != task_id || u64::try_from(revision) != Ok(task.revision()) {
        return Err(AppError::new(
            ErrorCode::ProjectCorrupted,
            "stored company task does not match its key or revision",
        )
        .with_field("task_id", task_id.to_string()));
    }
    Ok(task)
}

/// SQLite-backed task repository; interchangeable with `MemoryTaskRepository`.
pub struct SqliteTaskRepository {
    connection: Connection,
}

impl SqliteTaskRepository {
    /// Open (or create) a database and initialize the company task table.
    pub fn open(path: &Path) -> AppResult<Self> {
        let connection =
            Connection::open(path).map_err(|e| sqlite("opening company task database", e))?;
        Self::from_connection(connection)
    }

    /// Open an in-memory database, useful for tests and ephemeral hosts.
    pub fn in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory()
            .map_err(|e| sqlite("opening in-memory company task database", e))?;
        Self::from_connection(connection)
    }

    /// Adopt an already-configured connection (for example a shared handle).
    pub fn from_connection(connection: Connection) -> AppResult<Self> {
        configure(&connection)?;
        connection
            .execute_batch(SCHEMA)
            .map_err(|e| sqlite("initializing company task schema", e))?;
        Ok(Self { connection })
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }
}

impl TaskRepository for SqliteTaskRepository {
    fn insert(&mut self, task: Task) -> AppResult<Task> {
        let id = task.id().to_string();
        let revision = sql_revision(task.revision())?;
        let payload = encode(&task)?;
        let tx = self
            .connection
            .transaction()
            .map_err(|e| sqlite("starting task insert", e))?;
        let exists: Option<String> = tx
            .query_row(
                "SELECT task_id FROM company_tasks WHERE task_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| sqlite("checking existing task", e))?;
        if exists.is_some() {
            return Err(
                AppError::new(ErrorCode::InvalidArgument, "task already exists")
                    .with_field("task_id", id),
            );
        }
        tx.execute(
            "INSERT INTO company_tasks(task_id, revision, payload_json) VALUES (?1, ?2, ?3)",
            params![id, revision, payload],
        )
        .map_err(|e| sqlite("inserting company task", e))?;
        tx.commit()
            .map_err(|e| sqlite("committing task insert", e))?;
        Ok(task)
    }

    fn get(&self, id: TaskId) -> AppResult<Task> {
        let key = id.to_string();
        let payload: Option<(i64, String)> = self
            .connection
            .query_row(
                "SELECT revision, payload_json FROM company_tasks WHERE task_id = ?1",
                params![key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| sqlite("reading company task", e))?;
        match payload {
            Some((revision, text)) => decode(id, revision, &text),
            None => Err(AppError::new(ErrorCode::ProjectNotFound, "task not found")
                .with_field("task_id", key)),
        }
    }

    fn update(&mut self, task: Task, expected_revision: u64) -> AppResult<Task> {
        let id = task.id().to_string();
        let revision = sql_revision(task.revision())?;
        let payload = encode(&task)?;
        let tx = self
            .connection
            .transaction()
            .map_err(|e| sqlite("starting task update", e))?;
        let affected = tx
            .execute(
                "UPDATE company_tasks SET revision = ?1, payload_json = ?2
                 WHERE task_id = ?3 AND revision = ?4 AND revision < ?1",
                params![revision, payload, id, sql_revision(expected_revision)?],
            )
            .map_err(|e| {
                sqlite("updating company task", e).with_field("commit_state", "not_committed")
            })?;
        if affected != 1 {
            let actual: i64 = tx
                .query_row(
                    "SELECT revision FROM company_tasks WHERE task_id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| sqlite("reading stored task revision", e))?
                .ok_or_else(|| {
                    AppError::new(ErrorCode::ProjectNotFound, "task not found")
                        .with_field("task_id", id)
                })?;
            let actual = u64::try_from(actual)
                .map_err(|_| AppError::new(ErrorCode::ProjectCorrupted, "invalid task revision"))?;
            return Err(conflict_error(task.id(), expected_revision, actual));
        }
        tx.commit()
            .map_err(|e| sqlite("committing task update", e))?;
        Ok(task)
    }

    fn list(&self) -> AppResult<Vec<Task>> {
        let mut statement = self
            .connection
            .prepare("SELECT task_id, revision, payload_json FROM company_tasks ORDER BY task_id")
            .map_err(|e| sqlite("preparing company task list", e))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| sqlite("listing company tasks", e))?;
        let mut tasks = Vec::new();
        for row in rows {
            let (key, revision, payload) =
                row.map_err(|e| sqlite("reading company task row", e))?;
            let id = TaskId::parse(&key).map_err(|e| {
                AppError::new(
                    ErrorCode::ProjectCorrupted,
                    "invalid company task id in storage",
                )
                .with_source(e)
                .with_field("task_id", key)
            })?;
            tasks.push(decode(id, revision, &payload)?);
        }
        Ok(tasks)
    }
}
