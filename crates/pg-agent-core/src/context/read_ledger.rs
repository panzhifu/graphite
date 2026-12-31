//! Compact file-read ledger reconstructed from durable tool results.
//!
//! Compaction replaces old tool results with a summary, but the append-only
//! session log still holds every successful `developer.file.read` output.
//! Projecting a bounded ledger back into the model context keeps paths, file
//! hashes and already-read line ranges available after compaction and across
//! restarts without re-reading whole files from disk.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::session::{Session, SessionEvent};

const MAX_FILES: usize = 12;
const MAX_CHARS: usize = 1800;

#[derive(Default)]
struct FileEntry {
    workspace: String,
    path: String,
    hash: String,
    total_lines: usize,
    ranges: Vec<(usize, usize)>,
    reason: Option<String>,
}

fn is_file_read_tool(name: &str) -> bool {
    name == "developer.file.read" || name.ends_with(".file.read")
}

fn merge_range(ranges: &mut Vec<(usize, usize)>, start: usize, end: usize) {
    if start == 0 || start > end {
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

fn display_path(workspace: &str, path: &str) -> String {
    if workspace.is_empty() {
        return path.to_owned();
    }
    let root = std::path::Path::new(workspace)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if root.is_empty() {
        path.to_owned()
    } else {
        format!("{root}/{path}")
    }
}

fn format_ranges(ranges: &[(usize, usize)]) -> String {
    ranges
        .iter()
        .map(|(start, end)| {
            if start == end {
                start.to_string()
            } else {
                format!("{start}-{end}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Build a bounded ledger from successful file-read tool results in the
/// session's durable log. Returns `None` when the session has no file reads.
pub(crate) fn summary(session: &Session) -> Option<String> {
    let mut files: BTreeMap<String, FileEntry> = BTreeMap::new();
    for event in session.events() {
        let SessionEvent::ToolResult {
            name,
            output,
            ok: true,
            ..
        } = event
        else {
            continue;
        };
        if !is_file_read_tool(name) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(output) else {
            continue;
        };
        let path = value
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty());
        let Some(path) = path else {
            continue;
        };
        let workspace = value
            .get("workspace")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let hash = value
            .get("file_hash")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let start = value.get("start_line").and_then(Value::as_u64).unwrap_or(1) as usize;
        let end = value.get("end_line").and_then(Value::as_u64).unwrap_or(0) as usize;
        let total_lines = value
            .get("total_lines")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let key = format!("{workspace}\0{path}");
        let entry = files.entry(key).or_default();
        let fingerprint_changed = !entry.hash.is_empty() && !hash.is_empty() && entry.hash != hash;
        let total_changed =
            entry.total_lines != 0 && total_lines != 0 && entry.total_lines != total_lines;
        if fingerprint_changed || total_changed {
            entry.ranges.clear();
        }
        entry.workspace = workspace.to_owned();
        entry.path = path.to_owned();
        if !hash.is_empty() {
            entry.hash = hash.to_owned();
        }
        if total_lines != 0 {
            entry.total_lines = total_lines;
        }
        merge_range(&mut entry.ranges, start, end);
        if let Some(reason) = value
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
        {
            entry.reason = Some(reason.chars().take(120).collect());
        }
    }
    if files.is_empty() {
        return None;
    }
    let total_files = files.len();
    let mut lines = vec![
        "File read ledger (from developer.file.read results; preserved across compaction so path:line facts stay usable. Reuse recorded ranges when file_hash is unchanged; re-read only uncovered ranges, changed files, or after content loss):".to_owned(),
    ];
    for entry in files.values().take(MAX_FILES) {
        if entry.ranges.is_empty() {
            continue;
        }
        let hash = if entry.hash.is_empty() {
            "unknown".to_owned()
        } else {
            entry.hash.chars().take(8).collect()
        };
        let mut line = format!(
            "- {} [hash {hash}] lines {} of {}",
            display_path(&entry.workspace, &entry.path),
            format_ranges(&entry.ranges),
            entry.total_lines
        );
        if let Some(reason) = &entry.reason {
            line.push_str(&format!("; reason: {reason}"));
        }
        lines.push(line);
    }
    if total_files > MAX_FILES {
        lines.push(format!("- ... {} more files", total_files - MAX_FILES));
    }
    let mut text = lines.join("\n");
    if text.chars().count() > MAX_CHARS {
        text = text.chars().take(MAX_CHARS - 1).collect();
        text.push('…');
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{SessionId, ToolCallId};
    use serde_json::json;

    #[test]
    fn merges_ranges_and_resets_after_hash_change() {
        let mut session = Session::new(SessionId::new("ledger"));
        for (hash, start, end, total) in [
            ("aaaaaaaa1111", 1, 100, 300),
            ("aaaaaaaa1111", 101, 200, 300),
            ("bbbbbbbb2222", 1, 50, 301),
        ] {
            let call = ToolCallId::generate();
            session.append(SessionEvent::ToolCall {
                id: call.clone(),
                name: "developer.file.read".into(),
                arguments: json!({}),
            });
            session.append(SessionEvent::ToolResult {
                call_id: call,
                name: "developer.file.read".into(),
                output: json!({
                    "path": "src/lib.rs",
                    "workspace": "/repo",
                    "file_hash": hash,
                    "start_line": start,
                    "end_line": end,
                    "total_lines": total,
                    "content": "x"
                })
                .to_string(),
                ok: true,
            });
        }
        let summary = summary(&session).unwrap();
        assert!(summary.contains("repo/src/lib.rs"));
        assert!(summary.contains("hash bbbbbbbb"));
        assert!(summary.contains("lines 1-50 of 301"));
        assert!(!summary.contains("100-200"));
    }

    #[test]
    fn ignores_failed_and_unrelated_results() {
        let mut session = Session::new(SessionId::new("none"));
        let call = ToolCallId::generate();
        session.append(SessionEvent::ToolResult {
            call_id: call,
            name: "developer.file.read".into(),
            output: "{}".into(),
            ok: false,
        });
        assert!(summary(&session).is_none());
    }
}
