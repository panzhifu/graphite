//! Tokio-backed file operation locks: per-path serialization plus a global
//! exclusive lock that drains all path operations before it proceeds.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use tokio::runtime::{Builder, Runtime};
use tokio::sync::{
    OwnedRwLockReadGuard, OwnedRwLockWriteGuard, OwnedSemaphorePermit, RwLock, Semaphore,
};

/// Guard held for the duration of a file operation.
pub struct FileLockGuard {
    _path: Option<OwnedSemaphorePermit>,
    _global_read: Option<OwnedRwLockReadGuard<()>>,
    _global_write: Option<OwnedRwLockWriteGuard<()>>,
}

/// Per-path and global exclusive file operation lock manager.
pub struct FileLockManager {
    global: Arc<RwLock<()>>,
    paths: Mutex<HashMap<PathBuf, Weak<Semaphore>>>,
}

impl Default for FileLockManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FileLockManager {
    pub fn new() -> Self {
        Self {
            global: Arc::new(RwLock::new(())),
            paths: Mutex::new(HashMap::new()),
        }
    }

    /// Serialize operations on one path. Different paths remain concurrent.
    pub async fn lock_path(&self, path: &Path) -> FileLockGuard {
        let key = normalize_path(path);
        let semaphore = {
            let mut paths = self.paths.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(existing) = paths.get(&key).and_then(Weak::upgrade) {
                existing
            } else {
                let created = Arc::new(Semaphore::new(1));
                paths.insert(key, Arc::downgrade(&created));
                created
            }
        };
        let global_read = self.global.clone().read_owned().await;
        let permit = semaphore
            .acquire_owned()
            .await
            .unwrap_or_else(|_| unreachable!("semaphore is never closed"));
        FileLockGuard {
            _path: Some(permit),
            _global_read: Some(global_read),
            _global_write: None,
        }
    }

    /// Block every other file operation until the exclusive guard is dropped.
    pub async fn lock_exclusive(&self) -> FileLockGuard {
        let global_write = self.global.clone().write_owned().await;
        FileLockGuard {
            _path: None,
            _global_read: None,
            _global_write: Some(global_write),
        }
    }

    pub fn lock_path_blocking(&self, path: &Path) -> FileLockGuard {
        block_on(self.lock_path(path))
    }

    pub fn lock_exclusive_blocking(&self) -> FileLockGuard {
        block_on(self.lock_exclusive())
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    if let (Some(parent), Some(name)) = (absolute.parent(), absolute.file_name())
        && let Ok(parent) = std::fs::canonicalize(parent)
    {
        return parent.join(name);
    }
    absolute
}

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build file lock runtime")
    })
}

fn block_on<F: Future>(future: F) -> F::Output {
    runtime().block_on(future)
}

/// Process-wide file lock manager.
pub fn file_locks() -> &'static FileLockManager {
    static LOCKS: OnceLock<FileLockManager> = OnceLock::new();
    LOCKS.get_or_init(FileLockManager::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pg-file-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn same_path_serializes_while_different_paths_overlap() {
        let manager = Arc::new(FileLockManager::new());
        let dir = temp_dir();
        let a = dir.join("a.rs");
        let b = dir.join("b.rs");
        let first = manager.lock_path_blocking(&a);
        let (tx, rx) = std::sync::mpsc::channel();
        let manager2 = manager.clone();
        let a2 = a.clone();
        let handle = std::thread::spawn(move || {
            let _guard = manager2.lock_path_blocking(&a2);
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        let other = manager.lock_path_blocking(&b);
        drop(other);
        drop(first);
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn exclusive_lock_waits_for_path_locks_and_blocks_new_ones() {
        let manager = Arc::new(FileLockManager::new());
        let dir = temp_dir();
        let path = dir.join("a.rs");
        let path_guard = manager.lock_path_blocking(&path);
        let (tx, rx) = std::sync::mpsc::channel();
        let manager2 = manager.clone();
        let handle = std::thread::spawn(move || {
            let _guard = manager2.lock_exclusive_blocking();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        drop(path_guard);
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        handle.join().unwrap();
    }
}
