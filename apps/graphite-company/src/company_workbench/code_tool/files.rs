//! Read/list/edit/write/diff operations for the native filesystem tools.

use std::{fs, path::Path};

use pg_agent_core::AgentResult;
use serde_json::{Map, Value, json};

use super::observe::{self, FileVersion, WriteIntent};
use super::sandbox;
use super::workspace::{
    MAX_LIST_ENTRIES, MAX_READ_BYTES, MAX_READ_LINES, MAX_WRITE_BYTES, atomic_write, audit,
    check_keys, collect_entries, invalid, jailed_path, positive_usize, required_str,
    resolve_workspace,
};
use crate::company_workbench::permission_tool::CompanyPermissionContext;
use pg_shell::SandboxMode;

pub(super) fn list(
    ctx: &CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["workspace", "path", "depth"])?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, false)?;
    let relative = object.get("path").and_then(Value::as_str).unwrap_or("");
    let (root, _) = jailed_path(&workspace, relative, false)?;
    if !root.is_dir() {
        return Err(invalid("path is not a directory"));
    }
    let depth = positive_usize(object, "depth", 2)?.min(6);
    let mut entries = Vec::new();
    collect_entries(&workspace, &root, depth, &mut entries, MAX_LIST_ENTRIES);
    Ok(json!({
        "workspace": workspace,
        "entries": entries,
        "truncated": entries.len() >= MAX_LIST_ENTRIES
    }))
}

fn read_utf8_versioned(path: &Path) -> AgentResult<(String, FileVersion)> {
    let metadata =
        fs::metadata(path).map_err(|error| invalid(format!("cannot stat file: {error}")))?;
    if !metadata.is_file() {
        return Err(invalid("path is not a regular file"));
    }
    if metadata.len() > MAX_READ_BYTES {
        return Err(invalid(format!(
            "file too large ({} bytes > {MAX_READ_BYTES} bytes); use start_line/end_line not supported for huge files",
            metadata.len()
        )));
    }
    let bytes = fs::read(path).map_err(|error| invalid(format!("cannot read file: {error}")))?;
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        return Err(invalid("binary file is not readable as UTF-8 text"));
    }
    let text = String::from_utf8(bytes).map_err(|_| invalid("file is not valid UTF-8"))?;
    Ok((text, FileVersion::from_metadata(&metadata)))
}

pub(super) fn read(
    ctx: &CompanyPermissionContext,
    session_id: &str,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["workspace", "path", "start_line", "end_line"])?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, false)?;
    let (path, _) = jailed_path(&workspace, required_str(object, "path")?, false)?;
    let (text, version) = read_utf8_versioned(&path)?;
    observe::record_present(session_id, &path, version);
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let start = object
        .get("start_line")
        .and_then(Value::as_u64)
        .map(|value| value.max(1) as usize)
        .unwrap_or(1);
    if start > total && total > 0 {
        return Err(invalid(format!(
            "start_line {start} exceeds total_lines {total}"
        )));
    }
    let requested_end = object
        .get("end_line")
        .and_then(Value::as_u64)
        .map(|value| value as usize);
    let end = requested_end
        .unwrap_or(total)
        .min(total)
        .min(start.saturating_add(MAX_READ_LINES - 1));
    let mut content = String::new();
    for (index, line) in lines
        .iter()
        .enumerate()
        .skip(start - 1)
        .take(end.saturating_sub(start) + 1)
    {
        content.push_str(&format!("{}\\t{}\\n", index + 1, line));
    }
    Ok(json!({
        "path": path.strip_prefix(&workspace).unwrap_or(&path).to_string_lossy(),
        "total_lines": total,
        "start_line": start,
        "end_line": end.min(total),
        "truncated": end < total && requested_end.is_none_or(|requested| requested > end),
        "content": content
    }))
}

pub(super) fn edit(
    ctx: &mut CompanyPermissionContext,
    session_id: &str,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    if sandbox::current_mode(ctx, session_id) == SandboxMode::ReadOnly {
        return Err(sandbox::denied("read-only mode forbids file edits"));
    }
    check_keys(
        object,
        &["workspace", "path", "old_text", "new_text", "replace_all"],
    )?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, true)?;
    let relative = required_str(object, "path")?;
    if relative.trim().is_empty() {
        return Err(invalid("path must not be empty"));
    }
    let old_text = required_str(object, "old_text")?;
    if old_text.is_empty() {
        return Err(invalid("old_text must not be empty"));
    }
    let new_text = required_str(object, "new_text")?;
    let replace_all = object
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (path, _) = jailed_path(&workspace, relative, false)?;
    let observed = observe::require_present(session_id, &path, "edit")?;
    let (current, version) = read_utf8_versioned(&path)?;
    if version != observed {
        return Err(observe::stale(&path));
    }
    let matches = current.matches(old_text).count();
    if matches == 0 {
        return Err(invalid("old_text does not occur in file"));
    }
    if !replace_all && matches != 1 {
        return Err(invalid(format!(
            "old_text matched {matches} times; make it unique or set replace_all=true"
        )));
    }
    let updated = if replace_all {
        current.replace(old_text, new_text)
    } else {
        current.replacen(old_text, new_text, 1)
    };
    if updated.len() > MAX_WRITE_BYTES {
        return Err(invalid("resulting file exceeds 1 MiB limit"));
    }
    atomic_write(&path, updated.as_bytes())?;
    observe::refresh(session_id, &path)?;
    let relative = path
        .strip_prefix(&workspace)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    let replacements = if replace_all { matches } else { 1 };
    audit(
        ctx,
        &relative,
        "code.edit",
        &format!("replacements={replacements} bytes={}", updated.len()),
    );
    Ok(json!({
        "path": relative,
        "replacements": replacements,
        "bytes": updated.len()
    }))
}

pub(super) fn write(
    ctx: &mut CompanyPermissionContext,
    session_id: &str,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    if sandbox::current_mode(ctx, session_id) == SandboxMode::ReadOnly {
        return Err(sandbox::denied("read-only mode forbids file writes"));
    }
    check_keys(object, &["workspace", "path", "content", "overwrite"])?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, true)?;
    let relative_arg = required_str(object, "path")?;
    if relative_arg.trim().is_empty() {
        return Err(invalid("path must not be empty"));
    }
    let (path, _) = jailed_path(&workspace, relative_arg, true)?;
    let intent = observe::write_intent(session_id, &path)?;
    let overwrite = object
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if intent == WriteIntent::Replace && !overwrite {
        return Err(invalid("file exists; pass overwrite=true to replace it"));
    }
    let content = required_str(object, "content")?;
    if content.len() > MAX_WRITE_BYTES {
        return Err(invalid("content exceeds 1 MiB limit"));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| invalid(format!("cannot create directory: {error}")))?;
    }
    atomic_write(&path, content.as_bytes())?;
    observe::refresh(session_id, &path)?;
    let relative = path
        .strip_prefix(&workspace)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    let created = intent == WriteIntent::Create;
    audit(
        ctx,
        &relative,
        if created { "code.create" } else { "code.write" },
        &format!("bytes={}", content.len()),
    );
    Ok(json!({
        "path": relative,
        "created": created,
        "bytes": content.len()
    }))
}

pub(super) fn diff(
    ctx: &CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["workspace"])?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, false)?;
    let repo = pg_worktree::WorktreeRepo::open(&workspace)
        .map_err(|error| invalid(format!("not a git repository: {error}")))?;
    let diff = repo
        .working_diff()
        .map_err(|error| invalid(format!("git diff failed: {error}")))?;
    let files: Vec<Value> = diff
        .files
        .iter()
        .take(100)
        .map(|file| {
            json!({
                "status": file.status,
                "path": file.path,
                "binary": file.binary,
                "additions": file.additions,
                "deletions": file.deletions,
                "patch": file.patch.chars().take(20_000).collect::<String>()
            })
        })
        .collect();
    Ok(json!({
        "workspace": workspace,
        "branch": diff.branch,
        "files": files,
        "truncated": diff.files.len() > 100
    }))
}
