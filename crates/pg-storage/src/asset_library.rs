//! Content-addressed resource library queries.
//!
//! Asset bytes are written by `SqliteProjectStore::put_asset`; this module
//! exposes project/canvas reference queries and an orphan report. Reporting is
//! deliberately read-only: unreferenced assets are never deleted implicitly.

use crate::{SqliteProjectStore, error};
use pg_error::AppResult;
use pg_model::{DocumentId, ProjectId};
use rusqlite::params;

impl SqliteProjectStore {
    /// List all assets linked to a project, with the canvases referencing each.
    pub fn list_assets(&self, project: ProjectId) -> AppResult<Vec<AssetEntry>> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT a.hash, p.mime, a.size_bytes, a.created_at, a.last_used_at
                 FROM project_assets p JOIN assets a ON a.hash = p.hash
                 WHERE p.project_id = ?1 ORDER BY a.hash",
            )
            .map_err(|e| error::sqlite("querying asset library", e))?;
        let rows = statement
            .query_map(params![project.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| error::sqlite("querying asset library", e))?;
        let mut result = Vec::new();
        for row in rows {
            let (hash, mime, size_bytes, created_at, last_used_at) =
                row.map_err(|e| error::sqlite("querying asset library", e))?;
            let mut canvases = connection
                .prepare(
                    "SELECT canvas_id FROM canvas_assets WHERE project_id = ?1 AND hash = ?2
                     ORDER BY canvas_id",
                )
                .map_err(|e| error::sqlite("querying asset library", e))?;
            let canvas_ids = canvases
                .query_map(params![project.to_string(), hash.clone()], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(|e| error::sqlite("querying asset library", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| error::sqlite("querying asset library", e))?;
            result.push(AssetEntry {
                hash,
                mime,
                size_bytes,
                created_at,
                last_used_at,
                canvas_ids,
            });
        }
        Ok(result)
    }

    /// Record the assets referenced by a canvas. Derived metadata: safe to
    /// rewrite from the document snapshot on every save.
    pub fn record_canvas_assets(
        &self,
        project: ProjectId,
        canvas: DocumentId,
        hashes: &[String],
    ) -> AppResult<()> {
        let connection = self.connection();
        let tx = connection
            .unchecked_transaction()
            .map_err(|e| error::sqlite("querying asset library", e))?;
        tx.execute(
            "DELETE FROM canvas_assets WHERE project_id = ?1 AND canvas_id = ?2",
            params![project.to_string(), canvas.to_string()],
        )
        .map_err(|e| error::sqlite("querying asset library", e))?;
        for hash in hashes {
            tx.execute(
                "INSERT INTO canvas_assets(project_id, canvas_id, hash)
                 VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
                params![project.to_string(), canvas.to_string(), hash],
            )
            .map_err(|e| error::sqlite("querying asset library", e))?;
        }
        tx.commit()
            .map_err(|e| error::sqlite("committing canvas asset links", e))
    }

    /// Report asset files that no project references. Never deletes anything.
    pub fn orphan_assets(&self) -> AppResult<Vec<OrphanAsset>> {
        let connection = self.connection();
        let mut statement = connection
            .prepare("SELECT hash, size_bytes FROM assets")
            .map_err(|e| error::sqlite("querying asset library", e))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| error::sqlite("querying asset library", e))?;
        let mut result = Vec::new();
        for row in rows {
            let (hash, size_bytes) = row.map_err(|e| error::sqlite("querying asset library", e))?;
            let referenced: bool = connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_assets WHERE hash = ?1)",
                    params![hash],
                    |row| row.get(0),
                )
                .map_err(|e| error::sqlite("querying asset library", e))?;
            if !referenced {
                result.push(OrphanAsset {
                    hash,
                    size_bytes: size_bytes.max(0) as u64,
                });
            }
        }
        Ok(result)
    }
}

/// One asset known to a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetEntry {
    pub hash: String,
    pub mime: String,
    pub size_bytes: i64,
    pub created_at: i64,
    pub last_used_at: i64,
    /// Canvases that referenced this asset in the last recorded scan.
    pub canvas_ids: Vec<String>,
}

/// An asset on disk that no canvas references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanAsset {
    pub hash: String,
    pub size_bytes: u64,
}

/// MIME types accepted by the built-in image viewer.
pub const IMAGE_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/bmp",
];
/// MIME types recognised as video resources.
pub const VIDEO_MIMES: &[&str] = &[
    "video/mp4",
    "video/webm",
    "video/quicktime",
    "video/x-matroska",
];
/// MIME types recognised as audio resources.
pub const AUDIO_MIMES: &[&str] = &[
    "audio/mpeg",
    "audio/mp4",
    "audio/wav",
    "audio/ogg",
    "audio/flac",
];

/// Broad resource category used by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetKind {
    Image,
    Video,
    Audio,
    Other,
}

impl AssetKind {
    pub fn from_mime(mime: &str) -> Self {
        let mime = mime
            .split(';')
            .next()
            .unwrap_or(mime)
            .trim()
            .to_ascii_lowercase();
        if IMAGE_MIMES.contains(&mime.as_str()) {
            Self::Image
        } else if VIDEO_MIMES.contains(&mime.as_str()) {
            Self::Video
        } else if AUDIO_MIMES.contains(&mime.as_str()) {
            Self::Audio
        } else {
            Self::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_classification_is_case_insensitive_and_ignores_parameters() {
        assert_eq!(AssetKind::from_mime("Image/PNG"), AssetKind::Image);
        assert_eq!(
            AssetKind::from_mime("video/mp4; codecs=avc1"),
            AssetKind::Video
        );
        assert_eq!(AssetKind::from_mime("audio/mpeg"), AssetKind::Audio);
        assert_eq!(AssetKind::from_mime("text/plain"), AssetKind::Other);
    }
}
