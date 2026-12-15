use super::paths::{child, portable, regular_entry, write_new};
use super::{SqliteProjectStore, now_secs};
use crate::AssetKind;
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
    pub fn import_asset(&self, project: ProjectId, path: &Path) -> Result<AssetRef, String> {
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.put_asset(project, mime(path), &bytes)
    }

    pub(in crate::sqlite_store) fn put_folder_asset(
        &self,
        project: ProjectId,
        hash: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<AssetRef, String> {
        self.check_project(project)?;
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        self.write_asset(project, hash, mime, bytes)?;
        tx.commit().map_err(|e| e.to_string())?;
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
    ) -> Result<(), String> {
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
    ) -> Result<Vec<u8>, String> {
        self.check_project(project)?;
        if !valid_hash(&reference.hash) {
            return Err("Invalid asset reference".into());
        }
        let path: String = self
            .connection()
            .query_row(
                "SELECT relative_path FROM assets WHERE hash=?1",
                [&reference.hash],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        let relative = Path::new(&path);
        if !relative.starts_with("assets") || relative.file_name() != Some(reference.hash.as_ref())
        {
            return Err("Invalid asset path".into());
        }
        let bytes =
            fs::read(child(self.project_folder()?, relative)?).map_err(|e| e.to_string())?;
        if format!("{:x}", Sha256::digest(&bytes)) != reference.hash {
            return Err("Asset content does not match its hash".into());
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
    ) -> Result<(), String> {
        let now = now_secs() as i64;
        self.connection()
            .execute(
                "INSERT INTO assets(hash,size_bytes,relative_path,created_at,last_used_at)
             VALUES (?1,?2,?3,?4,?4) ON CONFLICT(hash) DO UPDATE SET
             relative_path=excluded.relative_path,size_bytes=excluded.size_bytes",
                params![hash, bytes as i64, portable(relative)?, now],
            )
            .map_err(|e| e.to_string())?;
        self.connection()
            .execute(
                "INSERT INTO project_assets(project_id,hash,mime,created_at,last_used_at)
             VALUES (?1,?2,?3,?4,?4) ON CONFLICT DO NOTHING",
                params![project.to_string(), hash, mime, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) fn scan_assets(&self, project: ProjectId) -> Result<(), String> {
        let root = self.project_folder()?;
        for dir in ["images", "videos", "audio", "files"] {
            let base = Path::new("assets").join(dir);
            for entry in fs::read_dir(child(root, &base)?).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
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
                    fs::read_to_string(sidecar).map_err(|e| e.to_string())?
                } else {
                    "application/octet-stream".into()
                };
                self.index_asset(
                    project,
                    hash,
                    &mime,
                    &base.join(hash),
                    entry.metadata().map_err(|e| e.to_string())?.len(),
                )?;
            }
        }
        Ok(())
    }

    pub(in crate::sqlite_store) fn persist_assets(
        &self,
        project: ProjectId,
        doc: &Document,
    ) -> Result<(), String> {
        for hash in doc.assets().hashes() {
            let bytes = doc
                .assets()
                .get_by_hash(&hash)
                .ok_or("Missing embedded asset")?;
            let mime = doc
                .assets()
                .mime_of(&hash)
                .unwrap_or("application/octet-stream");
            if !valid_hash(&hash) {
                return Err("Invalid asset hash".into());
            }
            if format!("{:x}", Sha256::digest(bytes)) != hash {
                return Err("Asset content mismatch".into());
            }
            self.write_asset(project, &hash, mime, bytes)?;
        }
        Ok(())
    }

    pub(in crate::sqlite_store) fn index_asset_links(
        &self,
        project: ProjectId,
        doc: &Document,
    ) -> Result<(), String> {
        let id = doc.id.to_string();
        self.connection()
            .execute(
                "DELETE FROM canvas_assets WHERE project_id=?1 AND canvas_id=?2",
                params![project.to_string(), id],
            )
            .map_err(|e| e.to_string())?;
        for hash in doc.assets().hashes() {
            self.connection()
                .execute(
                    "INSERT INTO canvas_assets(project_id,canvas_id,hash) VALUES (?1,?2,?3)",
                    params![project.to_string(), id, hash],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
