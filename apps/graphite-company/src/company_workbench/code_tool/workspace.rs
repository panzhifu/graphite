//! Shared workspace resolution, path jailing, file collection and audit helpers
//! for the native `developer.*` tools.

use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use pg_agent_core::{AgentError, AgentResult};
use pg_error::AppError;
use serde_json::{Map, Value};

use crate::company_workbench::permission_tool::CompanyPermissionContext;
use crate::company_workbench::permissions::capabilities;

pub(super) const MAX_READ_BYTES: u64 = 256 * 1024;
pub(super) const MAX_READ_LINES: usize = 500;
pub(super) const MAX_WRITE_BYTES: usize = 1024 * 1024;
pub(super) const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub(super) const MAX_LIST_ENTRIES: usize = 200;
pub(super) const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".next",
    ".venv",
];

static NEXT_SPILL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn invalid(message: impl Into<String>) -> AgentError {
    tool_error(AppError::new(
        pg_error::ErrorCode::InvalidArgument,
        message.into(),
    ))
}

pub(crate) fn tool_error(error: AppError) -> AgentError {
    AgentError::ToolFailed {
        name: "developer".into(),
        message: error.to_string(),
    }
}

pub(super) fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(format!("unknown argument `{key}`")));
    }
    Ok(())
}

pub(super) fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("`{key}` must be a string")))
}

pub(super) fn positive_usize(
    object: &Map<String, Value>,
    key: &str,
    default: usize,
) -> AgentResult<usize> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .map(|v| v as usize)
            .filter(|v| *v >= 1)
            .ok_or_else(|| invalid(format!("`{key}` must be a positive integer"))),
    }
}

pub(crate) fn resolve_workspace(
    ctx: &CompanyPermissionContext,
    workspace: &str,
    write: bool,
) -> AgentResult<PathBuf> {
    let requested = Path::new(workspace)
        .canonicalize()
        .map_err(|error| invalid(format!("workspace does not exist: {error}")))?;
    let company =
        pg_employee::directory::compat::DirectoryCompany::open_at(&ctx.workspace.config_root)
            .map_err(|error| invalid(format!("cannot open company directory: {error}")))?;
    let projects = company
        .projects()
        .map_err(|error| invalid(format!("cannot list projects: {error}")))?;
    let mut project_root_match = false;
    for project in projects
        .into_iter()
        .filter(|project| project.status == "active")
    {
        let root = match Path::new(&project.root_path).canonicalize() {
            Ok(root) => root,
            Err(_) => continue,
        };
        if requested == root {
            project_root_match = true;
            continue;
        }
        if let Ok(repo) = pg_worktree::WorktreeRepo::open(&root)
            && let Ok(worktrees) = repo.list_worktrees()
            && worktrees
                .iter()
                .filter_map(|path| path.canonicalize().ok())
                .any(|path| path == requested)
        {
            return Ok(requested);
        }
    }
    if project_root_match {
        if write {
            return Err(invalid(
                "write/edit tools are restricted to linked worktrees, not the main project root",
            ));
        }
        return Ok(requested);
    }
    Err(invalid(
        "workspace is not a registered active project root or linked worktree",
    ))
}

pub(super) fn safe_relative(path: &str) -> AgentResult<PathBuf> {
    let path = Path::new(path);
    if path.is_absolute() {
        return Err(invalid("path must be relative to workspace"));
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => return Err(invalid("path must not contain `..` or root components")),
        }
    }
    Ok(clean)
}

/// Resolve `relative` inside `workspace` and return `(canonical_path, is_new)`.
/// `is_new` is true only when the path did not exist and `allow_create` let a
/// canonical parent plus missing tail be returned.
pub(crate) fn jailed_path(
    workspace: &Path,
    relative: &str,
    allow_create: bool,
) -> AgentResult<(PathBuf, bool)> {
    let relative = safe_relative(relative)?;
    let candidate = workspace.join(&relative);
    if candidate.exists() {
        let canonical = candidate
            .canonicalize()
            .map_err(|error| invalid(format!("cannot resolve path: {error}")))?;
        if !canonical.starts_with(workspace) {
            return Err(invalid("path escapes workspace"));
        }
        return Ok((canonical, false));
    }
    if !allow_create {
        return Err(invalid(format!(
            "path does not exist: {}",
            relative.display()
        )));
    }
    let mut ancestor = candidate
        .parent()
        .ok_or_else(|| invalid("invalid file path"))?
        .to_path_buf();
    while !ancestor.exists() {
        ancestor = ancestor
            .parent()
            .ok_or_else(|| invalid("path escapes workspace"))?
            .to_path_buf();
    }
    let canonical_parent = ancestor
        .canonicalize()
        .map_err(|error| invalid(format!("cannot resolve parent: {error}")))?;
    if !canonical_parent.starts_with(workspace) {
        return Err(invalid("path escapes workspace"));
    }
    let tail = candidate
        .strip_prefix(&ancestor)
        .map_err(|_| invalid("path escapes workspace"))?;
    Ok((canonical_parent.join(tail), true))
}

pub(super) fn collect_entries(
    workspace: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<Value>,
    max: usize,
) {
    if depth == 0 || out.len() >= max {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<_> = read_dir.filter_map(Result::ok).collect();
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        if out.len() >= max {
            return;
        }
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        if is_dir && SKIP_DIRS.contains(&name.as_ref()) {
            continue;
        }
        let rel = path.strip_prefix(workspace).unwrap_or(&path);
        out.push(serde_json::json!({
            "path": rel.to_string_lossy().replace('\\', "/"),
            "kind": if is_dir { "dir" } else { "file" }
        }));
        if is_dir {
            collect_entries(workspace, &path, depth - 1, out, max);
        }
    }
}

pub(super) fn collect_search_files(workspace: &Path, max: usize) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut builder = ignore::WalkBuilder::new(workspace);
    builder
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !(entry.file_type().is_some_and(|kind| kind.is_dir())
                && SKIP_DIRS.contains(&name.as_ref()))
        });
    for result in builder.build() {
        let Ok(entry) = result else {
            continue;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let path = entry.path().to_path_buf();
        if path.starts_with(workspace) {
            files.push(path);
            if files.len() >= max {
                break;
            }
        }
    }
    files.sort();
    files
}

pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> AgentResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("file has no parent directory"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temp = parent.join(format!(
        ".{}.tmp-{}-{stamp}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file"),
        std::process::id()
    ));
    let permissions = fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());
    fs::write(&temp, bytes).map_err(|error| invalid(format!("cannot write temp file: {error}")))?;
    if let Some(permissions) = permissions {
        let _ = fs::set_permissions(&temp, permissions);
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(invalid(format!("cannot replace file: {error}")));
    }
    Ok(())
}

/// Write a spill file outside the repository for truncated result listings.
pub(super) fn spill(prefix: &str, content: &str) -> Option<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let path = std::env::temp_dir().join(format!(
        "graphite-{prefix}-{}-{nanos}-{}.txt",
        std::process::id(),
        NEXT_SPILL.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&path, content).ok()?;
    Some(path)
}

pub(crate) fn audit(ctx: &mut CompanyPermissionContext, path: &str, action: &str, detail: &str) {
    let target = format!("workspace:{path}");
    let _ = ctx.permissions.record_audit(
        &ctx.actor,
        &target,
        action,
        Some(capabilities::DEVELOPER_FS_WRITE),
        Some(detail),
    );
}
