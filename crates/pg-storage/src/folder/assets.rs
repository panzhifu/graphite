use super::paths::{child, portable, regular_entry, write_new};
use super::{SqliteProjectStore, now_secs};
use crate::{AssetKind, error};
use pg_error::AppResult;
use pg_model::{AssetRef, Document, ProjectId};
use rusqlite::params;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub(crate) fn mime(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "mov" => "video/quicktime",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    }
}

fn directory(mime: &str) -> &'static str {
    match AssetKind::from_mime(mime) {
        AssetKind::Image => "images",
        AssetKind::Audio => "audio",
        AssetKind::Video => "videos",
        AssetKind::Other => "files",
    }
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())
}

impl SqliteProjectStore {
    pub fn import_asset(&self, project: ProjectId, path: &Path) -> AppResult<AssetRef> {
        let bytes = fs::read(path).map_err(|e| error::io_at(path, e))?;
        self.put_asset(project, mime(path), &bytes)
    }

    pub(in crate::sqlite_store) fn put_folder_asset(
        &self,
        project: ProjectId,
        hash: &str,
        mime: &str,
        bytes: &[u8],
    ) -> AppResult<AssetRef> {
        self.check_project(project)?;
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(|e| error::sqlite("starting asset transaction", e))?;
        self.write_asset(project, hash, mime, bytes)?;
        tx.commit()
            .map_err(|e| error::sqlite("committing asset transaction", e))?;
        Ok(AssetRef {
            hash: hash.into(),
            mime: mime.into(),
        })
    }

    fn write_asset(
        &self,
        project: ProjectId,
        hash: &str,
        mime: &str,
        bytes: &[u8],
    ) -> AppResult<()> {
        let relative = Path::new("assets").join(directory(mime)).join(hash);
        let path = child(self.project_folder()?, &relative)?;
        if !path.exists() {
            write_new(&path, bytes)?;
        }
        let sidecar = path.with_extension("mime");
        if !regular_entry(&sidecar)? {
            write_new(&sidecar, mime.as_bytes())?;
        }
        self.index_asset(project, hash, mime, &relative, bytes.len() as u64)
    }

    pub(in crate::sqlite_store) fn get_folder_asset(
        &self,
        project: ProjectId,
        reference: &AssetRef,
    ) -> AppResult<Vec<u8>> {
        self.check_project(project)?;
        if !valid_hash(&reference.hash) {
            return Err(error::invalid("Invalid asset reference"));
        }
        let path: String = self
            .connection()
            .query_row(
                "SELECT relative_path FROM assets WHERE hash=?1",
                [&reference.hash],
                |row| row.get(0),
            )
            .map_err(|e| {
                if e == rusqlite::Error::QueryReturnedNoRows {
                    error::not_found("asset not found").with_field("hash", &reference.hash)
                } else {
                    error::sqlite("reading asset index", e)
                }
            })?;
        let relative = Path::new(&path);
        if !relative.starts_with("assets") || relative.file_name() != Some(reference.hash.as_ref())
        {
            return Err(error::corrupt("Invalid asset path"));
        }
        let asset_path = child(self.project_folder()?, relative)?;
        let bytes = fs::read(&asset_path).map_err(|e| error::io_at(&asset_path, e))?;
        if format!("{:x}", Sha256::digest(&bytes)) != reference.hash {
            return Err(error::corrupt("Asset content does not match its hash"));
        }
        Ok(bytes)
    }

    fn index_asset(
        &self,
        project: ProjectId,
        hash: &str,
        mime: &str,
        relative: &Path,
        bytes: u64,
    ) -> AppResult<()> {
        let now = now_secs() as i64;
        self.connection()
            .execute(
                "INSERT INTO assets(hash,size_bytes,relative_path,created_at,last_used_at)
             VALUES (?1,?2,?3,?4,?4) ON CONFLICT(hash) DO UPDATE SET
             relative_path=excluded.relative_path,size_bytes=excluded.size_bytes",
                params![hash, bytes as i64, portable(relative)?, now],
            )
            .map_err(|e| error::sqlite("indexing asset", e))?;
        self.connection()
            .execute(
                "INSERT INTO project_assets(project_id,hash,mime,created_at,last_used_at)
             VALUES (?1,?2,?3,?4,?4) ON CONFLICT DO NOTHING",
                params![project.to_string(), hash, mime, now],
            )
            .map_err(|e| error::sqlite("linking project asset", e))?;
        Ok(())
    }

    pub(super) fn scan_assets(&self, project: ProjectId) -> AppResult<()> {
        let root = self.project_folder()?;
        for dir in ["images", "videos", "audio", "files"] {
            let base = Path::new("assets").join(dir);
            let base_dir = child(root, &base)?;
            for entry in fs::read_dir(&base_dir).map_err(|e| error::io_at(&base_dir, e))? {
                let entry = entry.map_err(|e| error::io_at(&base_dir, e))?;
                let path = entry.path();
                let Some(hash) = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| valid_hash(s))
                else {
                    continue;
                };
                if !regular_entry(&path)? || !path.is_file() {
                    continue;
                }
                let sidecar = path.with_extension("mime");
                let mime = if regular_entry(&sidecar)? {
                    fs::read_to_string(&sidecar).map_err(|e| error::io_at(&sidecar, e))?
                } else {
                    "application/octet-stream".into()
                };
                self.index_asset(
                    project,
                    hash,
                    &mime,
                    &base.join(hash),
                    entry.metadata().map_err(|e| error::io_at(&path, e))?.len(),
                )?;
            }
        }
        Ok(())
    }

    pub(in crate::sqlite_store) fn persist_assets(
        &self,
        project: ProjectId,
        doc: &Document,
    ) -> AppResult<()> {
        Self::for_each_asset(doc, |hash, mime, bytes| {
            self.write_asset(project, hash, mime, bytes)
        })
    }

    pub(in crate::sqlite_store) fn reindex_existing_assets(
        &self,
        project: ProjectId,
        doc: &Document,
    ) -> AppResult<()> {
        Self::for_each_asset(doc, |hash, mime, bytes| {
            let relative = Path::new("assets").join(directory(mime)).join(hash);
            let path = child(self.project_folder()?, &relative)?;
            if fs::read(&path).map_err(|e| error::io_at(&path, e))? != bytes {
                return Err(error::corrupt("Stored asset content mismatch"));
            }
            self.index_asset(project, hash, mime, &relative, bytes.len() as u64)
        })
    }

    fn for_each_asset(
        doc: &Document,
        mut visit: impl FnMut(&str, &str, &[u8]) -> AppResult<()>,
    ) -> AppResult<()> {
        for hash in doc.assets().hashes() {
            let bytes = doc.assets().get_by_hash(&hash).ok_or_else(|| {
                error::corrupt("Missing embedded asset").with_field("hash", &hash)
            })?;
            let mime = doc
                .assets()
                .mime_of(&hash)
                .unwrap_or("application/octet-stream");
            if !valid_hash(&hash) {
                return Err(error::corrupt("Invalid asset hash").with_field("hash", &hash));
            }
            if format!("{:x}", Sha256::digest(bytes)) != hash {
                return Err(error::corrupt("Asset content mismatch").with_field("hash", &hash));
            }
            visit(&hash, mime, bytes)?;
        }
        Ok(())
    }

    pub(in crate::sqlite_store) fn index_asset_links(
        &self,
        project: ProjectId,
        doc: &Document,
    ) -> AppResult<()> {
        let id = doc.id.to_string();
        self.connection()
            .execute(
                "DELETE FROM canvas_assets WHERE project_id=?1 AND canvas_id=?2",
                params![project.to_string(), id],
            )
            .map_err(|e| error::sqlite("clearing canvas asset links", e))?;
        for hash in doc.assets().hashes() {
            self.connection()
                .execute(
                    "INSERT INTO canvas_assets(project_id,canvas_id,hash) VALUES (?1,?2,?3)",
                    params![project.to_string(), id, hash],
                )
                .map_err(|e| error::sqlite("linking canvas asset", e))?;
        }
        Ok(())
    }
}
