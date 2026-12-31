//! Per-session file read ledger: tracks the file fingerprint and which line
//! ranges have been read. It is advisory metadata for the model and never
//! blocks a re-read, because files can change and compaction can drop content.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, OnceLock},
};

use super::observe::FileVersion;

const MAX_LEDGER_ENTRIES: usize = 4096;

#[derive(Clone, Debug)]
struct FileReadState {
    version: FileVersion,
    hash: String,
    ranges: Vec<(usize, usize)>,
}

pub(super) struct ReadRecord {
    pub already_read: bool,
    pub read_ranges: Vec<String>,
}

type Key = (String, String);

fn store() -> &'static Mutex<HashMap<Key, FileReadState>> {
    static STORE: OnceLock<Mutex<HashMap<Key, FileReadState>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn key(session_id: &str, path: &Path) -> Key {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    (
        session_id.to_owned(),
        canonical.to_string_lossy().into_owned(),
    )
}

fn merge_ranges(ranges: &mut Vec<(usize, usize)>, start: usize, end: usize) {
    if start > end || start == 0 {
        return;
    }
    ranges.push((start, end));
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (from, to) in ranges.drain(..) {
        match merged.last_mut() {
            Some((_, last_to)) if from <= last_to.saturating_add(1) => {
                *last_to = (*last_to).max(to);
            }
            _ => merged.push((from, to)),
        }
    }
    *ranges = merged;
}

fn format_ranges(ranges: &[(usize, usize)]) -> Vec<String> {
    ranges
        .iter()
        .map(|(start, end)| {
            if start == end {
                start.to_string()
            } else {
                format!("{start}-{end}")
            }
        })
        .collect()
}

pub(super) fn record_read(
    session_id: &str,
    path: &Path,
    version: FileVersion,
    hash: &str,
    start: usize,
    end: usize,
) -> ReadRecord {
    let key = key(session_id, path);
    let mut guard = store().lock().unwrap_or_else(|error| error.into_inner());
    if !guard.contains_key(&key)
        && guard.len() >= MAX_LEDGER_ENTRIES
        && let Some(oldest) = guard.keys().next().cloned()
    {
        guard.remove(&oldest);
    }
    let entry = guard.entry(key).or_insert_with(|| FileReadState {
        version,
        hash: hash.to_owned(),
        ranges: Vec::new(),
    });
    if entry.version != version || entry.hash != hash {
        entry.version = version;
        entry.hash = hash.to_owned();
        entry.ranges.clear();
    }
    let already_read = entry
        .ranges
        .iter()
        .any(|(from, to)| *from <= start && end <= *to);
    merge_ranges(&mut entry.ranges, start, end);
    ReadRecord {
        already_read,
        read_ranges: format_ranges(&entry.ranges),
    }
}

pub(super) fn clear_path(session_id: &str, path: &Path) {
    let mut guard = store().lock().unwrap_or_else(|error| error.into_inner());
    guard.remove(&key(session_id, path));
}

pub(crate) fn clear_session(session_id: &str) {
    let mut guard = store().lock().unwrap_or_else(|error| error.into_inner());
    guard.retain(|(owner, _), _| owner != session_id);
}
