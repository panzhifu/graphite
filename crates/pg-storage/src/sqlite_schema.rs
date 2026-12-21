//! SQLite schema definition and versioned migrations.
//!
//! `schema_version` here is the database layout version only. It is independent
//! of `ProjectManifest::format_version`, `BINARY_VERSION` and
//! `DocumentSnapshot::FORMAT_VERSION`.

use std::time::{SystemTime, UNIX_EPOCH};

use pg_error::{AppError, AppResult, ErrorCode};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::error;

pub const SCHEMA_VERSION: u32 = 1;
const MIN_SUPPORTED: u32 = 1;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Open a database, enable WAL / foreign keys / busy timeout, and migrate it.
pub fn open_and_migrate(path: &std::path::Path) -> AppResult<Connection> {
    let mut connection =
        Connection::open(path).map_err(|e| error::sqlite("opening project database", e))?;
    configure(&connection)?;
    migrate(&mut connection)?;
    Ok(connection)
}

/// Configure a connection for single-process use with external readers.
pub fn configure(connection: &Connection) -> AppResult<()> {
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| error::sqlite("configuring project database", e))?;
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| error::sqlite("configuring project database", e))?;
    connection
        .pragma_update(None, "busy_timeout", 5000)
        .map_err(|e| error::sqlite("configuring project database", e))?;
    Ok(())
}

fn user_version(connection: &Connection) -> AppResult<u32> {
    let version: i32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| error::sqlite("reading database schema version", e))?;
    Ok(version as u32)
}

/// Bring the database to `SCHEMA_VERSION` using ordered transactions.
pub fn migrate(connection: &mut Connection) -> AppResult<()> {
    let mut version = user_version(connection)?;
    let mut fresh = version == 0;
    // A brand-new database reports user_version = 0; migrate from v1.
    if fresh && MIN_SUPPORTED <= 1 {
        version = 1;
    }
    if version > SCHEMA_VERSION {
        return Err(AppError::new(
            ErrorCode::ProjectVersionUnsupported,
            format!("database schema version {version} is newer than supported {SCHEMA_VERSION}"),
        )
        .with_field("schema_version", version.to_string())
        .with_field("supported_version", SCHEMA_VERSION.to_string()));
    }
    if version < MIN_SUPPORTED {
        return Err(AppError::new(
            ErrorCode::ProjectVersionUnsupported,
            format!("database schema version {version} is too old"),
        )
        .with_field("schema_version", version.to_string()));
    }
    while version < SCHEMA_VERSION || fresh {
        let target = if fresh { 1 } else { version + 1 };
        let tx = connection
            .transaction()
            .map_err(|e| error::sqlite("starting schema migration", e))?;
        apply(&tx, target)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![target, format!("schema-v{target}"), now_secs() as i64],
        )
        .map_err(|e| error::sqlite("recording schema migration", e))?;
        tx.pragma_update(None, "user_version", target as i32)
            .map_err(|e| error::sqlite("updating schema version", e))?;
        tx.commit()
            .map_err(|e| error::sqlite("committing schema migration", e))?;
        version = target;
        fresh = false;
    }
    Ok(())
}

fn apply(tx: &Transaction<'_>, version: u32) -> AppResult<()> {
    match version {
        1 => {
            tx.execute_batch(SCHEMA_V1)
                .map_err(|e| error::sqlite("applying schema v1", e))?;
            tx.execute(
                "INSERT INTO schema_meta(singleton, schema_version, min_supported, app_version, created_at, updated_at)
                 VALUES (1, ?1, ?2, ?3, ?4, ?4)",
                params![
                    SCHEMA_VERSION as i64,
                    MIN_SUPPORTED as i64,
                    env!("CARGO_PKG_VERSION"),
                    now_secs() as i64
                ],
            )
            .map_err(|e| error::sqlite("recording schema metadata", e))?;
            Ok(())
        }
        other => Err(AppError::operation_failed(format!(
            "unknown schema migration {other}"
        ))),
    }
}

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS schema_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    schema_version INTEGER NOT NULL,
    min_supported INTEGER NOT NULL,
    app_version TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    applied_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    format_version INTEGER NOT NULL,
    active_canvas_id TEXT,
    root_path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    deleted_at INTEGER
    -- active_canvas_id is validated in code; composite ON DELETE SET NULL would clear the PK
);
CREATE INDEX IF NOT EXISTS idx_projects_updated ON projects(updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_projects_name ON projects(name);

CREATE TABLE IF NOT EXISTS canvases (
    project_id TEXT NOT NULL,
    canvas_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    relative_path TEXT NOT NULL,
    snapshot_format_version INTEGER NOT NULL,
    binary_version INTEGER NOT NULL,
    document_schema_version INTEGER NOT NULL,
    byte_size INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    deleted_at INTEGER,
    PRIMARY KEY (project_id, canvas_id),
    UNIQUE (project_id, position),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_canvases_canvas_id ON canvases(canvas_id);

CREATE TABLE IF NOT EXISTS assets (
    hash TEXT PRIMARY KEY,
    size_bytes INTEGER NOT NULL,
    relative_path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS project_assets (
    project_id TEXT NOT NULL,
    hash TEXT NOT NULL,
    mime TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, hash, mime),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
    FOREIGN KEY (hash) REFERENCES assets(hash) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_project_assets_hash ON project_assets(hash);
CREATE TABLE IF NOT EXISTS canvas_assets (
    project_id TEXT NOT NULL,
    canvas_id TEXT NOT NULL,
    hash TEXT NOT NULL,
    PRIMARY KEY (project_id, canvas_id, hash),
    FOREIGN KEY (project_id, canvas_id) REFERENCES canvases(project_id, canvas_id) ON DELETE CASCADE,
    FOREIGN KEY (hash) REFERENCES assets(hash) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_canvas_assets_hash ON canvas_assets(hash);

CREATE TABLE IF NOT EXISTS canvas_sync_cursors (
    project_id TEXT NOT NULL,
    canvas_id TEXT NOT NULL,
    direction TEXT NOT NULL,
    lamport INTEGER NOT NULL,
    actor TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, canvas_id, direction),
    FOREIGN KEY (project_id, canvas_id) REFERENCES canvases(project_id, canvas_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS recent_projects (
    id TEXT PRIMARY KEY,
    project_id TEXT,
    name_snapshot TEXT NOT NULL,
    last_opened INTEGER NOT NULL,
    backend TEXT NOT NULL,
    locator TEXT NOT NULL,
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE SET NULL
);
CREATE INDEX IF NOT EXISTS idx_recent_last_opened ON recent_projects(last_opened DESC);

CREATE TABLE IF NOT EXISTS project_metadata (
    project_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, key),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS canvas_metadata (
    project_id TEXT NOT NULL,
    canvas_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, canvas_id, key),
    FOREIGN KEY (project_id, canvas_id) REFERENCES canvases(project_id, canvas_id) ON DELETE CASCADE
);
"#;

/// Read the current schema version, if the meta table exists.
pub fn current_schema_version(connection: &Connection) -> AppResult<Option<u32>> {
    connection
        .query_row(
            "SELECT schema_version FROM schema_meta WHERE singleton = 1",
            [],
            |row| row.get::<_, i32>(0).map(|v| v as u32),
        )
        .optional()
        .map_err(|e| error::sqlite("reading schema meta", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_migrates_to_current_version() {
        let mut connection = Connection::open_in_memory().unwrap();
        configure(&connection).unwrap();
        migrate(&mut connection).unwrap();
        assert_eq!(user_version(&connection).unwrap(), SCHEMA_VERSION);
        assert_eq!(
            current_schema_version(&connection).unwrap(),
            Some(SCHEMA_VERSION)
        );
        let count: i32 = connection
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn historical_version_one_database_migrates_to_current_version() {
        let root = std::env::temp_dir().join(format!(
            "graphite-schema-fixture-{}-{}",
            std::process::id(),
            pg_model::ProjectId::new()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("graphite.db");
        let connection = Connection::open(&path).unwrap();
        configure(&connection).unwrap();
        connection.execute_batch(SCHEMA_V1).unwrap();
        connection
            .execute(
                "INSERT INTO schema_meta(singleton, schema_version, min_supported, app_version, created_at, updated_at)
                 VALUES (1, 1, 1, 'fixture', 0, 0)",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO schema_migrations(version, name, applied_at) VALUES (1, 'schema-v1', 0)",
                [],
            )
            .unwrap();
        connection.pragma_update(None, "user_version", 1).unwrap();
        connection.close().unwrap();

        let mut connection = Connection::open(&path).unwrap();
        configure(&connection).unwrap();
        migrate(&mut connection).unwrap();
        assert_eq!(user_version(&connection).unwrap(), SCHEMA_VERSION);
        assert_eq!(
            current_schema_version(&connection).unwrap(),
            Some(SCHEMA_VERSION)
        );
        let tables_remain: i32 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('projects', 'canvases', 'canvas_sync_cursors', 'recent_projects')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables_remain, 4);
        connection.close().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
