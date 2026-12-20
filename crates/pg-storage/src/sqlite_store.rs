//! SQLite-backed project store: metadata in SQLite, canvas bytes and assets on
//! disk. See [DOC-022] for the schema and invariants.

use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use pg_model::{
    ActorId, AssetRef, BINARY_VERSION, Document, DocumentId, DocumentSnapshot, ProjectId,
    ProjectManifest, SyncCursor,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{
    error, project::CANVAS_DIR, sqlite_schema::open_and_migrate, sync_engine::SyncCursorDirection,
};
use pg_error::AppResult;

#[path = "folder/mod.rs"]
pub(crate) mod folder;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// A project store whose metadata lives in SQLite and whose bytes live on disk.
#[derive(Debug, Clone)]
pub struct SqliteProjectStore {
    db_path: PathBuf,
    projects_root: PathBuf,
    connection: Rc<Connection>,
    folder_project: Option<ProjectId>,
}

impl SqliteProjectStore {
    /// Open (or create) the SQLite database and ensure the schema is current.
    pub fn open(db_path: impl Into<PathBuf>, projects_root: impl Into<PathBuf>) -> AppResult<Self> {
        let db_path = db_path.into();
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).map_err(|e| error::io_at(parent, e))?;
        }
        let connection = open_and_migrate(&db_path)?;
        let projects_root = projects_root.into();
        fs::create_dir_all(&projects_root).map_err(|e| error::io_at(&projects_root, e))?;
        Ok(Self {
            db_path,
            projects_root,
            folder_project: None,
            connection: Rc::new(connection),
        })
    }

    /// Open with an existing connection that has already been migrated.
    pub fn with_connection(
        connection: Connection,
        db_path: impl Into<PathBuf>,
        projects_root: impl Into<PathBuf>,
    ) -> AppResult<Self> {
        let connection = Rc::new(connection);
        let projects_root = projects_root.into();
        fs::create_dir_all(&projects_root).map_err(|e| error::io_at(&projects_root, e))?;
        Ok(Self {
            db_path: db_path.into(),
            projects_root,
            folder_project: None,
            connection,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn projects_root(&self) -> &Path {
        &self.projects_root
    }

    fn project_dir(&self, id: ProjectId) -> PathBuf {
        if self.folder_project == Some(id) {
            return self.projects_root.clone();
        }
        self.projects_root.join(id.to_string())
    }

    fn canvas_path(&self, project: ProjectId, canvas: DocumentId) -> PathBuf {
        self.project_dir(project)
            .join(CANVAS_DIR)
            .join(format!("{canvas}.graphite"))
    }

    fn relative_canvas_path(canvas: DocumentId) -> String {
        format!("{CANVAS_DIR}/{canvas}.graphite")
    }

    fn asset_path(&self, hash: &str) -> PathBuf {
        self.projects_root
            .join("assets")
            .join(&hash[..hash.len().min(2)])
            .join(hash)
    }

    fn relative_asset_path(hash: &str) -> String {
        format!("assets/{}/{}", &hash[..hash.len().min(2)], hash)
    }

    /// Create a project with no canvases.
    pub fn create(&self, name: impl Into<String>) -> AppResult<ProjectManifest> {
        if self.folder_project.is_some() {
            return Err(error::invalid("only one project per folder"));
        }
        let id = ProjectId::new();
        let now = now_secs();
        let root_path = id.to_string();
        let full_dir = self.project_dir(id);
        fs::create_dir_all(full_dir.join(CANVAS_DIR))
            .map_err(|e| error::io_at(&full_dir.join(CANVAS_DIR), e))?;
        fs::create_dir_all(full_dir.join("assets"))
            .map_err(|e| error::io_at(&full_dir.join("assets"), e))?;
        let connection = self.connection();
        let tx = connection
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting project creation", e))?;
        tx.execute(
            "INSERT INTO projects(id, name, format_version, active_canvas_id, root_path, created_at, updated_at)
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?5)",
            params![
                id.to_string(),
                name.into(),
                pg_model::project::PROJECT_FORMAT_VERSION as i64,
                root_path,
                now as i64
            ],
        )
        .map_err(|e| error::sqlite("inserting project row", e))?;
        tx.execute(
            "INSERT INTO recent_projects(id, project_id, name_snapshot, last_opened, backend, locator)
             VALUES (?1, ?2, ?3, ?4, 'sqlite', ?5)",
            params![id.to_string(), id.to_string(), name_of(&tx, id)?, now as i64, id.to_string()],
        )
        .map_err(|e| error::sqlite("recording recent project", e))?;
        tx.commit()
            .map_err(|e| error::sqlite("committing project creation", e))?;
        Ok(ProjectManifest::new(id, name_of(connection, id)?, now))
    }

    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }

    fn require_project(&self, project: ProjectId) -> AppResult<()> {
        if self.folder_project.is_some_and(|id| id != project) {
            return Err(error::stale("Project identity mismatch"));
        }
        Ok(())
    }

    /// Read a persisted pull or push cursor for one canvas.
    pub fn sync_cursor(
        &self,
        project: ProjectId,
        canvas: DocumentId,
        direction: SyncCursorDirection,
    ) -> AppResult<Option<SyncCursor>> {
        self.require_project(project)?;
        let row: Option<(i64, String)> = self
            .connection()
            .query_row(
                "SELECT lamport, actor FROM canvas_sync_cursors
                 WHERE project_id=?1 AND canvas_id=?2 AND direction=?3",
                params![project.to_string(), canvas.to_string(), direction.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| error::sqlite("reading sync cursor", e))?;
        let Some((lamport, actor)) = row else {
            return Ok(None);
        };
        let actor = ActorId::parse(&actor)
            .map_err(|e| error::corrupt("invalid persisted sync cursor actor").with_source(e))?;
        Ok(Some(SyncCursor {
            lamport: lamport as u64,
            actor,
        }))
    }

    /// Persist a pull or push cursor, replacing any previous value.
    pub fn set_sync_cursor(
        &self,
        project: ProjectId,
        canvas: DocumentId,
        direction: SyncCursorDirection,
        cursor: SyncCursor,
    ) -> AppResult<()> {
        self.require_project(project)?;
        self.connection()
            .execute(
                "INSERT INTO canvas_sync_cursors(
                    project_id, canvas_id, direction, lamport, actor, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(project_id, canvas_id, direction) DO UPDATE SET
                    lamport=excluded.lamport, actor=excluded.actor,
                    updated_at=excluded.updated_at",
                params![
                    project.to_string(),
                    canvas.to_string(),
                    direction.as_str(),
                    cursor.lamport as i64,
                    cursor.actor.to_string(),
                    now_secs() as i64
                ],
            )
            .map_err(|e| error::sqlite("writing sync cursor", e))?;
        Ok(())
    }

    /// Load a manifest by project id and refresh recent-projects timestamp.
    pub fn open_project(&self, id: ProjectId) -> AppResult<ProjectManifest> {
        let manifest = self.read_manifest(id)?;
        let now = now_secs();
        self.connection()
            .execute(
                "UPDATE recent_projects SET last_opened = ?2 WHERE project_id = ?1",
                params![id.to_string(), now as i64],
            )
            .map_err(|e| error::sqlite("updating recent project", e))?;
        Ok(manifest)
    }

    fn read_manifest(&self, id: ProjectId) -> AppResult<ProjectManifest> {
        let connection = self.connection();
        let row: Option<(String, i32, Option<String>, i64, i64)> = connection
            .query_row(
                "SELECT name, format_version, active_canvas_id, created_at, updated_at
                 FROM projects WHERE id = ?1 AND deleted_at IS NULL",
                params![id.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| error::sqlite("reading project manifest", e))?;
        let (name, format_version, active, created, updated) = row.ok_or_else(|| {
            error::not_found(format!("project {id} not found"))
                .with_field("project", id.to_string())
        })?;
        let raw_canvas_ids = connection
            .prepare(
                "SELECT canvas_id FROM canvases
                 WHERE project_id = ?1 AND deleted_at IS NULL ORDER BY position",
            )
            .map_err(|e| error::sqlite("reading project canvases", e))?
            .query_map(params![id.to_string()], |row| row.get::<_, String>(0))
            .map_err(|e| error::sqlite("reading project canvases", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| error::sqlite("reading project canvases", e))?;
        let mut canvas_ids = Vec::with_capacity(raw_canvas_ids.len());
        for value in &raw_canvas_ids {
            canvas_ids.push(DocumentId::parse(value).map_err(|e| {
                error::corrupt("invalid canvas ID in project index").with_source(e)
            })?);
        }
        Ok(ProjectManifest {
            format_version: format_version as u32,
            id,
            name,
            canvas_ids,
            active_canvas: active
                .map(|value| {
                    DocumentId::parse(&value).map_err(|e| {
                        error::corrupt("invalid active canvas ID in project index").with_source(e)
                    })
                })
                .transpose()?,
            created_at: created as u64,
            updated_at: updated as u64,
        })
    }

    /// List manifests ordered by most recently updated.
    pub fn list(&self) -> AppResult<Vec<ProjectManifest>> {
        let ids: Vec<String> = self
            .connection()
            .prepare("SELECT id FROM projects WHERE deleted_at IS NULL ORDER BY updated_at DESC")
            .map_err(|e| error::sqlite("listing projects", e))?
            .query_map([], |row| row.get(0))
            .map_err(|e| error::sqlite("listing projects", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| error::sqlite("listing projects", e))?;
        let mut result = Vec::new();
        for id in ids {
            if let Ok(parsed) = ProjectId::parse(&id)
                && let Ok(manifest) = self.read_manifest(parsed)
            {
                result.push(manifest);
            }
        }
        Ok(result)
    }

    /// Persist a manifest's mutable fields (name, active canvas, order).
    pub fn save_manifest(&self, manifest: &ProjectManifest) -> AppResult<()> {
        if self.folder_project.is_some() {
            return self.save_folder_manifest(manifest);
        }
        let connection = self.connection();
        let tx = connection
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting manifest update", e))?;
        let exists: Option<i32> = tx
            .query_row(
                "SELECT 1 FROM projects WHERE id = ?1 AND deleted_at IS NULL",
                params![manifest.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| error::sqlite("reading project row", e))?;
        if exists.is_none() {
            return Err(error::not_found(format!(
                "project {} not found",
                manifest.id
            )));
        }
        // Temporarily move positions into a disjoint range, then assign the
        // manifest order to avoid UNIQUE(project_id, position) conflicts.
        tx.execute(
            "UPDATE canvases SET position = position + 1000000 WHERE project_id = ?1",
            params![manifest.id.to_string()],
        )
        .map_err(|e| error::sqlite("reordering canvases", e))?;
        for (position, canvas_id) in manifest.canvas_ids.iter().enumerate() {
            let updated = tx
                .execute(
                    "UPDATE canvases SET position = ?3 WHERE project_id = ?1 AND canvas_id = ?2",
                    params![
                        manifest.id.to_string(),
                        canvas_id.to_string(),
                        position as i64
                    ],
                )
                .map_err(|e| error::sqlite("reordering canvases", e))?;
            if updated == 0 {
                return Err(error::not_found(format!(
                    "canvas {canvas_id} not found in project"
                )));
            }
        }
        tx.execute(
            "UPDATE projects SET name = ?2, active_canvas_id = ?3, updated_at = ?4
             WHERE id = ?1",
            params![
                manifest.id.to_string(),
                manifest.name,
                manifest.active_canvas.map(|id| id.to_string()),
                now_secs() as i64
            ],
        )
        .map_err(|e| error::sqlite("updating manifest", e))?;
        tx.commit()
            .map_err(|e| error::sqlite("committing manifest update", e))?;
        Ok(())
    }

    /// Stage metadata and publish the new canvas without overwriting existing files.
    pub fn add_canvas(
        &self,
        project: ProjectId,
        document: &Document,
    ) -> AppResult<ProjectManifest> {
        if self.folder_project.is_some() {
            return self.add_named_canvas(
                project,
                document,
                Path::new(&format!("{}.graphite", document.id)),
            );
        }
        let manifest = self.read_manifest(project)?;
        if manifest.canvas_ids.contains(&document.id) {
            self.save_canvas(project, document)?;
            return self.read_manifest(project);
        }
        let bytes = document.to_binary()?;
        let path = self.canvas_path(project, document.id);
        let now = now_secs() as i64;
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting canvas registration", e))?;
        tx.execute(
            "INSERT INTO canvases(project_id, canvas_id, position, relative_path,
                snapshot_format_version, binary_version, document_schema_version,
                byte_size, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
            params![
                project.to_string(),
                document.id.to_string(),
                manifest.canvas_ids.len() as i64,
                Self::relative_canvas_path(document.id),
                DocumentSnapshot::FORMAT_VERSION,
                BINARY_VERSION,
                document.schema_version,
                bytes.len() as i64,
                now
            ],
        )
        .map_err(|e| error::sqlite("inserting canvas row", e))?;
        tx.execute(
            "UPDATE projects SET active_canvas_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![project.to_string(), document.id.to_string(), now],
        )
        .map_err(|e| error::sqlite("updating active canvas", e))?;
        folder::paths::write_new(&path, &bytes)?;
        if let Err(commit_error) = tx.commit() {
            let error = error::sqlite("committing canvas registration", commit_error);
            fs::remove_file(&path)
                .map_err(|e| error::io_at(&path, e).context(error.to_string()))?;
            return Err(error);
        }
        self.read_manifest(project)
    }

    /// Load canvas bytes from disk and deserialize with version checks.
    pub fn load_canvas(&self, project: ProjectId, canvas: DocumentId) -> AppResult<Document> {
        let path = self.registered_canvas_path(project, canvas)?;
        let bytes = fs::read(&path).map_err(|e| error::io_at(&path, e))?;
        let document = Document::from_binary(&bytes)?;
        if document.id != canvas {
            return Err(error::corrupt(format!(
                "canvas id mismatch: expected {canvas}, found {}",
                document.id
            ))
            .with_field("expected_canvas", canvas.to_string())
            .with_field("actual_canvas", document.id.to_string()));
        }
        Ok(document)
    }

    /// Save canvas bytes atomically and update metadata.
    pub fn save_canvas(&self, project: ProjectId, document: &Document) -> AppResult<()> {
        let path = self.registered_canvas_path(project, document.id)?;
        let bytes = document.to_binary()?;
        self.ensure_canvas_identity(&path, document.id)?;
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting canvas save", e))?;
        let updated = tx.execute(
            "UPDATE canvases SET snapshot_format_version=?3, binary_version=?4, document_schema_version=?5,
             byte_size=?6, updated_at=?7 WHERE project_id=?1 AND canvas_id=?2 AND deleted_at IS NULL",
            params![
                project.to_string(),
                document.id.to_string(),
                DocumentSnapshot::FORMAT_VERSION,
                BINARY_VERSION,
                document.schema_version,
                bytes.len() as i64,
                now_secs() as i64
            ]
        ).map_err(|e| error::sqlite("updating canvas row", e))?;
        if updated != 1 {
            return Err(error::not_found(format!(
                "canvas {} is not registered in project {project}",
                document.id
            )));
        }
        if self.folder_project.is_some() {
            self.persist_assets(project, document)?;
            self.index_asset_links(project, document)?;
        }
        folder::write_atomic(&path, &bytes)?;
        tx.commit()
            .map_err(|e| error::sqlite("committing canvas save", e))
    }

    /// Remove a canvas row, compact positions, then delete its file.
    pub fn remove_canvas(
        &self,
        project: ProjectId,
        canvas: DocumentId,
    ) -> AppResult<ProjectManifest> {
        if self.folder_project.is_some() {
            let relative = self.canvas_relative(project, canvas)?;
            self.trash_entry(&relative)?;
            return self.read_manifest(project);
        }
        let connection = self.connection();
        let tx = connection
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting canvas removal", e))?;
        let position: Option<i64> = tx
            .query_row(
                "SELECT position FROM canvases
                 WHERE project_id = ?1 AND canvas_id = ?2 AND deleted_at IS NULL",
                params![project.to_string(), canvas.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| error::sqlite("reading canvas position", e))?;
        let Some(position) = position else {
            return Err(error::not_found(format!(
                "canvas {canvas} not found in project {project}"
            )));
        };
        let active: Option<String> = tx
            .query_row(
                "SELECT active_canvas_id FROM projects WHERE id = ?1",
                params![project.to_string()],
                |row| row.get(0),
            )
            .map_err(|e| error::sqlite("reading active canvas", e))?;
        tx.execute(
            "DELETE FROM canvases WHERE project_id = ?1 AND canvas_id = ?2",
            params![project.to_string(), canvas.to_string()],
        )
        .map_err(|e| error::sqlite("removing canvas row", e))?;
        tx.execute(
            "UPDATE canvases SET position = position - 1
             WHERE project_id = ?1 AND position > ?2",
            params![project.to_string(), position],
        )
        .map_err(|e| error::sqlite("compacting canvas positions", e))?;
        if active.as_deref() == Some(canvas.to_string().as_str()) {
            let next: Option<String> = tx
                .query_row(
                    "SELECT canvas_id FROM canvases WHERE project_id = ?1 ORDER BY position LIMIT 1",
                    params![project.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| error::sqlite("reading next active canvas", e))?;
            tx.execute(
                "UPDATE projects SET active_canvas_id = ?2, updated_at = ?3 WHERE id = ?1",
                params![project.to_string(), next, now_secs() as i64],
            )
            .map_err(|e| error::sqlite("updating active canvas", e))?;
        }
        tx.commit()
            .map_err(|e| error::sqlite("committing canvas removal", e))?;
        let _ = fs::remove_file(self.canvas_path(project, canvas));
        self.read_manifest(project)
    }

    /// Store asset bytes on disk and index them by SHA-256 hash.
    pub fn put_asset(
        &self,
        project: ProjectId,
        mime: impl AsRef<str>,
        bytes: &[u8],
    ) -> AppResult<AssetRef> {
        use sha2::{Digest, Sha256};
        let hash: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if self.folder_project.is_some() {
            return self.put_folder_asset(project, &hash, mime.as_ref(), bytes);
        }
        let path = self.asset_path(&hash);
        if !path.exists() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| error::io_at(parent, e))?;
            }
            let tmp = path.with_extension("tmp");
            fs::write(&tmp, bytes).map_err(|e| error::io_at(&tmp, e))?;
            fs::rename(&tmp, &path).map_err(|e| error::io_at(&tmp, e))?;
        }
        let now = now_secs() as i64;
        let connection = self.connection();
        let tx = connection
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting asset write", e))?;
        tx.execute(
            "INSERT INTO assets(hash, size_bytes, relative_path, created_at, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(hash) DO UPDATE SET last_used_at = excluded.last_used_at",
            params![
                hash,
                bytes.len() as i64,
                Self::relative_asset_path(&hash),
                now
            ],
        )
        .map_err(|e| error::sqlite("indexing asset", e))?;
        tx.execute(
            "INSERT INTO project_assets(project_id, hash, mime, created_at, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(project_id, hash, mime) DO UPDATE SET last_used_at = excluded.last_used_at",
            params![project.to_string(), hash, mime.as_ref(), now],
        )
        .map_err(|e| error::sqlite("linking project asset", e))?;
        tx.commit()
            .map_err(|e| error::sqlite("committing asset write", e))?;
        Ok(AssetRef {
            hash,
            mime: mime.as_ref().to_string(),
        })
    }

    /// Read asset bytes by hash (MIME is ignored, matching current behavior).
    pub fn get_asset(&self, project: ProjectId, reference: &AssetRef) -> AppResult<Vec<u8>> {
        let linked: Option<String> = self
            .connection()
            .query_row(
                "SELECT hash FROM project_assets WHERE project_id = ?1 AND hash = ?2",
                params![project.to_string(), reference.hash],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| error::sqlite("reading project asset link", e))?;
        if linked.is_none() {
            return Err(error::not_found(format!(
                "asset {} not linked to project {project}",
                reference.hash
            ))
            .with_field("hash", &reference.hash));
        }
        if self.folder_project.is_some() {
            return self.get_folder_asset(project, reference);
        }
        let path = self.asset_path(&reference.hash);
        fs::read(&path).map_err(|e| error::io_at(&path, e))
    }

    /// Import a directory-backed project into SQLite. Files are copied into
    /// the projects root; metadata is inserted transactionally.
    pub fn import_directory_project(
        &self,
        source: &crate::ProjectStore,
        project_id: ProjectId,
    ) -> AppResult<ProjectManifest> {
        if self.folder_project.is_some() {
            return Err(error::invalid("choose a new project folder for import"));
        }
        let manifest = source.open(project_id)?;
        let source_dir = source.project_dir(project_id);
        let target_dir = self.project_dir(project_id);
        fs::create_dir_all(target_dir.join(CANVAS_DIR))
            .map_err(|e| error::io_at(&target_dir.join(CANVAS_DIR), e))?;
        fs::create_dir_all(target_dir.join("assets"))
            .map_err(|e| error::io_at(&target_dir.join("assets"), e))?;

        let connection = self.connection();
        let tx = connection
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting project import", e))?;
        tx.execute(
            "INSERT INTO projects(id, name, format_version, active_canvas_id, root_path, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, format_version = excluded.format_version,
                active_canvas_id = excluded.active_canvas_id, updated_at = excluded.updated_at",
            params![
                project_id.to_string(),
                manifest.name,
                manifest.format_version as i64,
                manifest.active_canvas.map(|id| id.to_string()),
                project_id.to_string(),
                manifest.created_at as i64,
                manifest.updated_at as i64
            ],
        )
        .map_err(|e| error::sqlite("importing project row", e))?;
        for (position, canvas_id) in manifest.canvas_ids.iter().enumerate() {
            // Copy canvas bytes from the source directory.
            let source_canvas = source_dir
                .join(CANVAS_DIR)
                .join(format!("{canvas_id}.graphite"));
            let bytes = fs::read(&source_canvas).map_err(|e| error::io_at(&source_canvas, e))?;
            let target_canvas = self.canvas_path(project_id, *canvas_id);
            if let Some(parent) = target_canvas.parent() {
                fs::create_dir_all(parent).map_err(|e| error::io_at(parent, e))?;
            }
            fs::write(&target_canvas, &bytes).map_err(|e| error::io_at(&target_canvas, e))?;
            let snapshot = DocumentSnapshot::from_binary(&bytes)?;
            tx.execute(
                "INSERT INTO canvases(project_id, canvas_id, position, relative_path,
                    snapshot_format_version, binary_version, document_schema_version,
                    byte_size, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
                 ON CONFLICT(project_id, canvas_id) DO UPDATE SET position = excluded.position,
                    snapshot_format_version = excluded.snapshot_format_version,
                    binary_version = excluded.binary_version,
                    document_schema_version = excluded.document_schema_version,
                    byte_size = excluded.byte_size, updated_at = excluded.updated_at, deleted_at = NULL",
                params![
                    project_id.to_string(),
                    canvas_id.to_string(),
                    position as i64,
                    Self::relative_canvas_path(*canvas_id),
                    snapshot.format_version as i64,
                    BINARY_VERSION as i64,
                    snapshot.schema_version as i64,
                    bytes.len() as i64,
                    manifest.updated_at as i64
                ],
            )
            .map_err(|e| error::sqlite("importing canvas row", e))?;
        }
        tx.execute(
            "INSERT INTO recent_projects(id, project_id, name_snapshot, last_opened, backend, locator)
             VALUES (?1, ?2, ?3, ?4, 'sqlite', ?2)
             ON CONFLICT(id) DO UPDATE SET last_opened = excluded.last_opened",
            params![
                project_id.to_string(),
                project_id.to_string(),
                manifest.name,
                now_secs() as i64
            ],
        )
        .map_err(|e| error::sqlite("recording imported project", e))?;
        tx.commit()
            .map_err(|e| error::sqlite("committing project import", e))?;
        self.read_manifest(project_id)
    }

    /// Export a SQLite project back to the directory-based format.
    pub fn export_directory_project(
        &self,
        project_id: ProjectId,
        target: &mut crate::ProjectStore,
    ) -> AppResult<ProjectManifest> {
        let manifest = self.read_manifest(project_id)?;
        let target_dir = target.project_dir(project_id);
        fs::create_dir_all(target_dir.join(CANVAS_DIR))
            .map_err(|e| error::io_at(&target_dir.join(CANVAS_DIR), e))?;
        for canvas_id in &manifest.canvas_ids {
            let source = self.registered_canvas_path(project_id, *canvas_id)?;
            let dest = target_dir
                .join(CANVAS_DIR)
                .join(format!("{canvas_id}.graphite"));
            fs::copy(&source, &dest).map_err(|e| error::io_at(&source, e))?;
        }
        target.save_manifest(&manifest)?;
        Ok(manifest)
    }
}

fn name_of(connection: &Connection, id: ProjectId) -> AppResult<String> {
    connection
        .query_row(
            "SELECT name FROM projects WHERE id = ?1",
            params![id.to_string()],
            |row| row.get(0),
        )
        .map_err(|e| error::sqlite("reading project name", e))
}

#[cfg(test)]
#[path = "sqlite_store_tests.rs"]
mod tests;
