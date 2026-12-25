//! SQLite schema definition and initialization.
//!
//! `schema_version` here is the database layout version only. It is independent
//! of `ProjectManifest::format_version`, `BINARY_VERSION` and
//! `DocumentSnapshot::FORMAT_VERSION`.

use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use pg_error::{AppError, AppResult, ErrorCode};
use rusqlite::{Connection, OpenFlags, OptionalExtension, config::DbConfig, params};

use crate::error;

pub const SCHEMA_VERSION: u32 = 1;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Open a current database or initialize an empty one.
pub fn open_and_migrate(path: &Path) -> AppResult<Connection> {
    if !path.as_os_str().is_empty() && path != Path::new(":memory:") {
        check_pending_journal(path)?;
    }
    let mut connection =
        Connection::open(path).map_err(|e| error::sqlite("opening project database", e))?;
    migrate(&mut connection)?;
    configure_validated(&connection)?;
    Ok(connection)
}

fn check_pending_journal(path: &Path) -> AppResult<()> {
    let exists = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        Path::new(&name)
            .try_exists()
            .map_err(|e| error::io_at(path, e))
    };
    let wal = exists("-wal")?;
    let journal = exists("-journal")?;
    if !wal && !journal {
        return Ok(());
    }
    // Closing the last writable reader can checkpoint a WAL even after a rejected open.
    let exclusive = wal && !journal && !exists("-shm")?;
    let flags = if exclusive {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(path, flags)
        .map_err(|e| error::sqlite("opening database for schema check", e))?;
    if exclusive {
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .map_err(|e| error::sqlite("preserving pending WAL", e))?;
        db.pragma_update(None, "locking_mode", "EXCLUSIVE")
            .map_err(|e| error::sqlite("checking WAL without shared memory", e))?;
    }
    check_schema(&db)?;
    Ok(())
}

/// Configure a connection for single-process use with external readers.
pub fn configure(connection: &Connection) -> AppResult<()> {
    check_schema(connection)?;
    configure_validated(connection)
}

fn configure_validated(connection: &Connection) -> AppResult<()> {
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

enum Schema {
    Empty,
    Current,
}

fn check_schema(connection: &Connection) -> AppResult<Schema> {
    let version = user_version(connection)?;
    let unsupported = |reason: &str| {
        AppError::new(
            ErrorCode::ProjectVersionUnsupported,
            format!("{reason} (user_version {version}, supported {SCHEMA_VERSION})"),
        )
        .with_field("schema_version", version.to_string())
        .with_field("supported_version", SCHEMA_VERSION.to_string())
    };
    match version {
        0 => {
            let occupied: bool = connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema)",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| error::sqlite("checking for existing database objects", e))?;
            if occupied {
                return Err(unsupported("nonempty database has no version"));
            }
            Ok(Schema::Empty)
        }
        SCHEMA_VERSION => {
            let has_meta = connection
                .table_exists(Some("main"), "schema_meta")
                .map_err(|e| error::sqlite("checking for schema metadata", e))?;
            if !has_meta || current_schema_version(connection)? != Some(SCHEMA_VERSION) {
                return Err(unsupported("missing or inconsistent schema metadata"));
            }
            Ok(Schema::Current)
        }
        _ => Err(unsupported("unsupported database version")),
    }
}

/// Initialize only an empty database. Existing layouts require an exact version match.
pub fn migrate(connection: &mut Connection) -> AppResult<()> {
    let tx = connection
        .transaction()
        .map_err(|e| error::sqlite("starting schema check", e))?;
    if let Schema::Empty = check_schema(&tx)? {
        tx.execute_batch(SCHEMA_V1)
            .map_err(|e| error::sqlite("creating database schema", e))?;
        let now = now_secs() as i64;
        tx.execute(
            "INSERT INTO schema_meta(singleton, schema_version, min_supported, app_version, created_at, updated_at)
             VALUES (1, ?1, ?1, ?2, ?3, ?3)",
            params![SCHEMA_VERSION, env!("CARGO_PKG_VERSION"), now],
        )
        .map_err(|e| error::sqlite("recording schema metadata", e))?;
        tx.execute(
            "INSERT INTO schema_migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![SCHEMA_VERSION, format!("schema-v{SCHEMA_VERSION}"), now],
        )
        .map_err(|e| error::sqlite("recording schema migration", e))?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(|e| error::sqlite("updating schema version", e))?;
    }
    tx.commit()
        .map_err(|e| error::sqlite("committing database schema", e))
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
            "SELECT schema_version FROM main.schema_meta WHERE singleton = 1",
            [],
            |row| row.get::<_, i32>(0).map(|v| v as u32),
        )
        .optional()
        .map_err(|e| error::sqlite("reading schema meta", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SqliteProjectStore;
    use sha2::{Digest, Sha256};
    use std::fs;

    fn assert_rejected(path: &Path) {
        let digest = || Sha256::digest(fs::read(path).unwrap());
        let before = digest();
        let code = open_and_migrate(path).err().map(|error| error.code);
        assert_eq!(digest(), before, "database changed on open: {code:?}");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        assert_eq!(code, Some(ErrorCode::ProjectVersionUnsupported));
    }

    #[test]
    fn rejected_wal_is_not_checkpointed_on_close() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.db");
        let db = open_and_migrate(&source).unwrap();
        let second = open_and_migrate(&source).unwrap();
        assert_eq!(
            current_schema_version(&second).unwrap(),
            Some(SCHEMA_VERSION)
        );
        drop(second);
        db.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert_eq!(
            open_and_migrate(&source).unwrap_err().code,
            ErrorCode::ProjectVersionUnsupported
        );
        let copy = tempfile::tempdir().unwrap();
        let path = copy.path().join("project.db");
        let wal = copy.path().join("project.db-wal");
        fs::copy(&source, &path).unwrap();
        fs::copy(root.path().join("source.db-wal"), &wal).unwrap();
        let digest = || Sha256::digest(fs::read(&path).unwrap());
        let before = digest();
        let pending = fs::read(&wal).unwrap();
        assert_eq!(
            open_and_migrate(&path).unwrap_err().code,
            ErrorCode::ProjectVersionUnsupported
        );
        assert_eq!(digest(), before);
        assert_eq!(fs::read(wal).unwrap(), pending);
        assert_eq!(fs::read_dir(copy.path()).unwrap().count(), 2);
    }

    #[test]
    fn unversioned_objects_are_never_initialized() {
        for sql in ["CREATE TABLE legacy(id)", "CREATE VIEW legacy AS SELECT 1"] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("project.db");
            Connection::open(&path).unwrap().execute_batch(sql).unwrap();
            assert_rejected(&path);
        }
    }

    #[test]
    fn future_version_preserves_delete_journal_mode() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("graphite.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert_rejected(&path);
    }

    #[test]
    fn negative_version_is_rejected_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("project.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", -1)
            .unwrap();
        assert_rejected(&path);
    }

    #[test]
    fn current_header_requires_matching_metadata() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("project.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", SCHEMA_VERSION)
            .unwrap();
        assert_rejected(&path);
        for version in [0, SCHEMA_VERSION + 1] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("project.db");
            let db = open_and_migrate(&path).unwrap();
            db.execute("UPDATE schema_meta SET schema_version=?1", [version])
                .unwrap();
            drop(db);
            assert_rejected(&path);
        }
    }

    #[test]
    fn direct_configuration_and_initialization_refuse_unversioned_objects() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("project.db");
        let mut db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE legacy(id)").unwrap();
        let before = fs::read(&path).unwrap();
        assert_eq!(
            migrate(&mut db).unwrap_err().code,
            ErrorCode::ProjectVersionUnsupported
        );
        assert_eq!(
            configure(&db).unwrap_err().code,
            ErrorCode::ProjectVersionUnsupported
        );
        drop(db);
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn empty_file_and_current_central_and_folder_stores_reopen() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("graphite.db");
        fs::write(&path, []).unwrap();
        let projects = root.path().join("projects");
        let central = SqliteProjectStore::open(&path, &projects).unwrap();
        let manifest = central.create("central").unwrap();
        drop(central);
        let central = SqliteProjectStore::open(&path, &projects).unwrap();
        assert_eq!(central.open_project(manifest.id).unwrap().name, "central");
        let (folder, project) = SqliteProjectStore::create_folder(root.path(), "local").unwrap();
        drop(folder);
        let (folder, reopened) =
            SqliteProjectStore::open_folder(&root.path().join("local")).unwrap();
        assert_eq!(reopened.id, project.id);
        for db in [central.connection(), folder.connection()] {
            assert_eq!(user_version(db).unwrap(), SCHEMA_VERSION);
            assert_eq!(current_schema_version(db).unwrap(), Some(SCHEMA_VERSION));
            let mode: String = db
                .pragma_query_value(None, "journal_mode", |row| row.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
            let count: i32 = db
                .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 1);
        }
    }

    #[test]
    fn fresh_database_initializes_to_current_version() {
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
    fn existing_version_one_database_reopens_without_rewriting_metadata() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("graphite.db");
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

        let before = fs::read(&path).unwrap();
        let connection = open_and_migrate(&path).unwrap();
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
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
