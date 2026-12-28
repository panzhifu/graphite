//! Per-session file observation state for read-before-write and version CAS
//! checks, modeled after dsh's `fs-observation-policy` but kept in-process.

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Mutex, OnceLock},
    time::UNIX_EPOCH,
};

use pg_agent_core::{AgentError, AgentResult};

use super::workspace::{invalid, tool_error};

const MAX_OBSERVATIONS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileVersion {
    len: u64,
    modified_ns: u128,
}

impl FileVersion {
    pub(super) fn from_metadata(metadata: &fs::Metadata) -> Self {
        let modified_ns = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        Self {
            len: metadata.len(),
            modified_ns,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Observation {
    Present(FileVersion),
    Absent,
}

type Key = (String, String);

fn store() -> &'static Mutex<HashMap<Key, Observation>> {
    static STORE: OnceLock<Mutex<HashMap<Key, Observation>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn key(session_id: &str, path: &Path) -> Key {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    (
        session_id.to_owned(),
        canonical.to_string_lossy().into_owned(),
    )
}

fn insert(key: Key, observation: Observation) {
    let mut guard = store().lock().unwrap_or_else(|error| error.into_inner());
    if !guard.contains_key(&key)
        && guard.len() >= MAX_OBSERVATIONS
        && let Some(oldest) = guard.keys().next().cloned()
    {
        guard.remove(&oldest);
    }
    guard.insert(key, observation);
}

pub(super) fn lookup(session_id: &str, path: &Path) -> Option<Observation> {
    let guard = store().lock().unwrap_or_else(|error| error.into_inner());
    guard.get(&key(session_id, path)).copied()
}

pub(super) fn record_present(session_id: &str, path: &Path, version: FileVersion) {
    insert(key(session_id, path), Observation::Present(version));
}

pub(super) fn record_absent(session_id: &str, path: &Path) {
    insert(key(session_id, path), Observation::Absent);
}

pub(crate) fn clear_session(session_id: &str) {
    let mut guard = store().lock().unwrap_or_else(|error| error.into_inner());
    guard.retain(|(owner, _), _| owner != session_id);
}

/// Current version of a regular file, or `None` when it does not exist.
pub(super) fn current_version(path: &Path) -> AgentResult<Option<FileVersion>> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(FileVersion::from_metadata(&metadata))),
        Ok(_) => Err(invalid(format!(
            "path is not a regular file: {}",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(tool_error(pg_error::AppError::new(
            pg_error::ErrorCode::StorageIoError,
            format!("cannot stat file: {error}"),
        ))),
    }
}

/// Record the post-mutation observation for `path` (present or absent).
pub(super) fn refresh(session_id: &str, path: &Path) -> AgentResult<()> {
    match current_version(path)? {
        Some(version) => record_present(session_id, path, version),
        None => record_absent(session_id, path),
    }
    Ok(())
}

pub(super) fn not_observed(path: &Path, verb: &str) -> AgentError {
    invalid(format!(
        "FS_NOT_OBSERVED: {verb} requires reading \"{}\" first",
        path.display()
    ))
}

pub(super) fn not_found(path: &Path) -> AgentError {
    invalid(format!(
        "FS_NOT_FOUND: \"{}\" does not exist",
        path.display()
    ))
}

pub(super) fn stale(path: &Path) -> AgentError {
    invalid(format!(
        "FS_STALE_VERSION: \"{}\" changed since it was read",
        path.display()
    ))
}

pub(super) fn overwrite_not_observed(path: &Path) -> AgentError {
    invalid(format!(
        "FS_NOT_OBSERVED: cannot overwrite existing \"{}\" without reading it first",
        path.display()
    ))
}

/// Version guard for mutations of an existing file (`edit`/`delete`/`move`
/// source): the file must have been observed present and unchanged since then.
pub(super) fn require_present(
    session_id: &str,
    path: &Path,
    verb: &str,
) -> AgentResult<FileVersion> {
    let observed = match lookup(session_id, path) {
        Some(observed) => observed,
        None => return Err(not_observed(path, verb)),
    };
    let Observation::Present(observed_version) = observed else {
        return Err(not_found(path));
    };
    match current_version(path)? {
        None => Err(not_found(path)),
        Some(current) if current != observed_version => Err(stale(path)),
        Some(current) => Ok(current),
    }
}

/// Version guard for replacing or creating a file (`write`/patch `add`).
pub(super) fn write_intent(session_id: &str, path: &Path) -> AgentResult<WriteIntent> {
    let current = current_version(path)?;
    let observed = lookup(session_id, path);
    match (current, observed) {
        (None, Some(Observation::Present(_))) => Err(stale(path)),
        (None, _) => Ok(WriteIntent::Create),
        (Some(_), None) => Err(overwrite_not_observed(path)),
        (Some(_), Some(Observation::Absent)) => Err(stale(path)),
        (Some(current), Some(Observation::Present(observed_version))) => {
            if current != observed_version {
                Err(stale(path))
            } else {
                Ok(WriteIntent::Replace)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WriteIntent {
    Create,
    Replace,
}

#[cfg(test)]
pub(super) fn clear_all() {
    store()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clear();
}
