use std::{
    fs::{self, File},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use pg_error::{AppError, AppResult};
use pg_model::{Document, DocumentId, DocumentSnapshot};
use sha2::{Digest, Sha256};

use crate::{error, sqlite_store::folder::paths};

/// A standalone file and the exact disk revision observed by this editor.
#[derive(Clone, Debug)]
pub struct CanvasFile {
    path: PathBuf,
    id: DocumentId,
    revision: [u8; 32],
}

impl CanvasFile {
    pub fn open(path: &Path) -> AppResult<(Document, Self)> {
        let path = absolute_canvas(path)?;
        paths::regular_entry(&path)?;
        let bytes = fs::read(&path).map_err(|e| error::io_at(&path, e))?;
        let document = decode(&bytes)?;
        let file = Self {
            path,
            id: document.id,
            revision: Sha256::digest(&bytes).into(),
        };
        Ok((document, file))
    }

    /// Publish a new file only. An existing destination is always a conflict.
    pub fn save_as(path: &Path, document: &Document) -> AppResult<Self> {
        let path = absolute_canvas(path)?;
        if paths::regular_entry(&path)? {
            return Err(conflict());
        }
        let bytes = document.to_binary()?;
        let temp = paths::prepare_file(&path, &bytes)?;
        temp.persist_noclobber(&path).map_err(|e| {
            if e.error.kind() == ErrorKind::AlreadyExists {
                conflict()
            } else {
                error::io_at(&path, e.error)
            }
        })?;
        Ok(Self {
            path,
            id: document.id,
            revision: Sha256::digest(&bytes).into(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Advance the revision only after a successful atomic replacement.
    pub fn save(&mut self, document: &Document) -> AppResult<()> {
        if self.id != document.id {
            return Err(conflict());
        }
        self.replace(&document.to_binary()?)
    }

    pub(crate) fn revision(&self) -> [u8; 32] {
        self.revision
    }

    pub(crate) fn replace(&mut self, bytes: &[u8]) -> AppResult<()> {
        let temp = paths::prepare_file(&self.path, bytes)?;
        self.publish(temp.into_temp_path())?;
        self.revision = Sha256::digest(bytes).into();
        Ok(())
    }

    fn publish(&self, temp: tempfile::TempPath) -> AppResult<()> {
        let _guard = lock_target(&self.path)?;
        let current = fs::read(&self.path).map_err(|e| error::io_at(&self.path, e))?;
        let revision: [u8; 32] = Sha256::digest(current).into();
        if self.revision != revision {
            return Err(conflict());
        }
        temp.persist(&self.path)
            .map_err(|e| error::io_at(&self.path, e.error))
    }
}

fn absolute_canvas(path: &Path) -> AppResult<PathBuf> {
    if !paths::is_canvas(path) {
        return Err(error::invalid("Canvas files require a .graphite extension"));
    }
    std::path::absolute(path).map_err(|e| error::io_at(path, e))
}

fn conflict() -> AppError {
    error::stale("Canvas destination already exists or has changed")
}

pub(crate) fn lock_target(path: &Path) -> AppResult<File> {
    let guard = acquire_lock(path)?;
    if !paths::regular_entry(path)? {
        return Err(conflict());
    }
    Ok(guard)
}

#[cfg(windows)]
fn acquire_lock(path: &Path) -> AppResult<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // Windows cannot replace an open destination. Serialize cooperating writers
    // with an exclusive sibling that the OS removes even on process exit.
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path.with_extension("graphite.lock"))
        .map_err(|e| {
            if e.kind() == ErrorKind::AlreadyExists || e.raw_os_error() == Some(32) {
                conflict()
            } else {
                error::io_at(path, e)
            }
        })
}

#[cfg(not(windows))]
fn acquire_lock(path: &Path) -> AppResult<File> {
    if !paths::regular_entry(path)? {
        return Err(conflict());
    }
    let file = File::open(path).map_err(|e| error::io_at(path, e))?;
    file.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => conflict(),
        std::fs::TryLockError::Error(e) => error::io_at(path, e),
    })?;
    Ok(file)
}

pub(crate) fn decode(bytes: &[u8]) -> AppResult<Document> {
    Document::from_binary(bytes)
}

pub(crate) struct PendingCanvas {
    target: PathBuf,
    temp: tempfile::TempPath,
    previous: Option<CanvasFile>,
}

impl PendingCanvas {
    pub(crate) fn prepare(target: PathBuf, id: DocumentId, bytes: &[u8]) -> AppResult<Self> {
        let previous = if paths::regular_entry(&target)? {
            let (current, file) = CanvasFile::open(&target)?;
            if current.id != id {
                return Err(conflict());
            }
            Some(file)
        } else {
            None
        };
        let temp = paths::prepare_file(&target, bytes)?.into_temp_path();
        Ok(Self {
            target,
            temp,
            previous,
        })
    }

    pub(crate) fn copy(
        source: &Path,
        target: PathBuf,
        id: DocumentId,
    ) -> AppResult<(Self, u32, usize)> {
        paths::regular_entry(source)?;
        let bytes = fs::read(source).map_err(|e| error::io_at(source, e))?;
        let snapshot = DocumentSnapshot::from_binary(&bytes)?;
        if snapshot.id != id {
            return Err(error::corrupt("Canvas identity mismatch"));
        }
        Ok((
            Self::prepare(target, id, &bytes)?,
            snapshot.schema_version,
            bytes.len(),
        ))
    }

    pub(crate) fn publish(self) -> AppResult<()> {
        if let Some(file) = self.previous {
            file.publish(self.temp)
        } else {
            self.temp
                .persist_noclobber(&self.target)
                .map_err(|e| error::io_at(&self.target, e.error))
        }
    }
}

pub(crate) fn validate_removal(path: &Path, id: DocumentId) -> AppResult<Option<File>> {
    if !paths::regular_entry(path)? {
        return Ok(None);
    }
    let guard = lock_target(path)?;
    let bytes = fs::read(path).map_err(|e| error::io_at(path, e))?;
    if DocumentSnapshot::from_binary(&bytes)?.id != id {
        return Err(conflict());
    }
    Ok(Some(guard))
}
