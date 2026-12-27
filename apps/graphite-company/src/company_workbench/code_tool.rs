//! First-phase native programming tools restricted to registered project
//! workspaces. Reads allow project roots and linked worktrees; writes are only
//! allowed inside linked worktrees.

use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_error::AppError;
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

const MAX_READ_BYTES: u64 = 256 * 1024;
const MAX_READ_LINES: usize = 500;
const MAX_WRITE_BYTES: usize = 1024 * 1024;
const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 200;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".next",
    ".venv",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeOp {
    List,
    Read,
    Search,
    Edit,
    Write,
    Diff,
}

impl CodeOp {
    pub const ALL: [Self; 6] = [
        Self::List,
        Self::Read,
        Self::Search,
        Self::Edit,
        Self::Write,
        Self::Diff,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::List => "developer.file.list",
            Self::Read => "developer.file.read",
            Self::Search => "developer.code.search",
            Self::Edit => "developer.file.edit",
            Self::Write => "developer.file.write",
            Self::Diff => "developer.workspace.diff",
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Edit | Self::Write => ToolRisk::Write,
            _ => ToolRisk::ReadOnly,
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Edit | Self::Write => capabilities::DEVELOPER_FS_WRITE,
            _ => capabilities::DEVELOPER_FS_READ,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::List => {
                "List files under a registered project root or linked worktree. Read-only, path-jailed, ignores build/VCS directories. Requires developer.fs.read."
            }
            Self::Read => {
                "Read a UTF-8 text file from a registered project root or linked worktree with line numbers (start_line/end_line, max 500 lines, 256 KiB). Requires developer.fs.read."
            }
            Self::Search => {
                "Search literal text across files in a registered project root or linked worktree; returns path, line, column and preview. Requires developer.fs.read."
            }
            Self::Edit => {
                "Replace exact text in an existing file inside a linked worktree (never the main project root). Fails unless old_text matches exactly once unless replace_all=true. Requires developer.fs.write."
            }
            Self::Write => {
                "Create or overwrite a UTF-8 file inside a linked worktree (never the main project root); parent directories are created. Existing files require overwrite=true. Requires developer.fs.write."
            }
            Self::Diff => {
                "Return the working-tree diff (branch, changed files, additions/deletions, patch) for a registered project root or linked worktree. Requires developer.fs.read."
            }
        }
    }

    fn parameters(self) -> Value {
        let workspace = json!({"type": "string", "description": "Registered project root path or linked worktree path."});
        match self {
            Self::List => json!({
                "type": "object",
                "properties": {
                    "workspace": workspace,
                    "path": {"type": "string", "description": "Relative subdirectory; defaults to workspace root."},
                    "depth": {"type": "integer", "minimum": 1, "maximum": 6}
                },
                "required": ["workspace"],
                "additionalProperties": false
            }),
            Self::Read => json!({
                "type": "object",
                "properties": {
                    "workspace": workspace,
                    "path": {"type": "string"},
                    "start_line": {"type": "integer", "minimum": 1},
                    "end_line": {"type": "integer", "minimum": 1}
                },
                "required": ["workspace", "path"],
                "additionalProperties": false
            }),
            Self::Search => json!({
                "type": "object",
                "properties": {
                    "workspace": workspace,
                    "query": {"type": "string"},
                    "max_results": {"type": "integer", "minimum": 1, "maximum": 200}
                },
                "required": ["workspace", "query"],
                "additionalProperties": false
            }),
            Self::Edit => json!({
                "type": "object",
                "properties": {
                    "workspace": workspace,
                    "path": {"type": "string"},
                    "old_text": {"type": "string"},
                    "new_text": {"type": "string"},
                    "replace_all": {"type": "boolean"}
                },
                "required": ["workspace", "path", "old_text", "new_text"],
                "additionalProperties": false
            }),
            Self::Write => json!({
                "type": "object",
                "properties": {
                    "workspace": workspace,
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                    "overwrite": {"type": "boolean"}
                },
                "required": ["workspace", "path", "content"],
                "additionalProperties": false
            }),
            Self::Diff => json!({
                "type": "object",
                "properties": {"workspace": workspace},
                "required": ["workspace"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct CodeTool {
    op: CodeOp,
}

impl CodeTool {
    pub fn all() -> Vec<Self> {
        CodeOp::ALL.into_iter().map(|op| Self { op }).collect()
    }
}

impl Tool<CompanyPermissionContext> for CodeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.op.name().into(),
            description: self.op.description().into(),
            parameters: self.op.parameters(),
            risk: self.op.risk(),
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let value = match self.op {
            CodeOp::List => list(ctx, object)?,
            CodeOp::Read => read(ctx, object)?,
            CodeOp::Search => search(ctx, object)?,
            CodeOp::Edit => edit(ctx, object)?,
            CodeOp::Write => write(ctx, object)?,
            CodeOp::Diff => diff(ctx, object)?,
        };
        serde_json::to_string(&value).map_err(|error| invalid(format!("serialize: {error}")))
    }
}

fn invalid(message: impl Into<String>) -> AgentError {
    tool_error(AppError::new(
        pg_error::ErrorCode::InvalidArgument,
        message.into(),
    ))
}

fn tool_error(error: AppError) -> AgentError {
    AgentError::ToolFailed {
        name: "developer".into(),
        message: error.to_string(),
    }
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(format!("unknown argument `{key}`")));
    }
    Ok(())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("`{key}` must be a string")))
}

fn positive_usize(object: &Map<String, Value>, key: &str, default: usize) -> AgentResult<usize> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .map(|v| v as usize)
            .filter(|v| *v >= 1)
            .ok_or_else(|| invalid(format!("`{key}` must be a positive integer"))),
    }
}

fn resolve_workspace(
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

fn safe_relative(path: &str) -> AgentResult<PathBuf> {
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

fn jailed_path(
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

fn read_utf8(path: &Path) -> AgentResult<String> {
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
    String::from_utf8(bytes).map_err(|_| invalid("file is not valid UTF-8"))
}

fn list(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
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

fn collect_entries(workspace: &Path, dir: &Path, depth: usize, out: &mut Vec<Value>, max: usize) {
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
        out.push(json!({
            "path": rel.to_string_lossy().replace('\\', "/"),
            "kind": if is_dir { "dir" } else { "file" }
        }));
        if is_dir {
            collect_entries(workspace, &path, depth - 1, out, max);
        }
    }
}

fn collect_files(workspace: &Path, dir: &Path, out: &mut Vec<PathBuf>, max: usize) {
    if out.len() >= max {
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
        if is_dir {
            if !SKIP_DIRS.contains(&name.as_ref()) {
                collect_files(workspace, &path, out, max);
            }
        } else if path.is_file() && path.starts_with(workspace) {
            out.push(path);
        }
    }
}

fn read(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["workspace", "path", "start_line", "end_line"])?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, false)?;
    let (path, _) = jailed_path(&workspace, required_str(object, "path")?, false)?;
    let text = read_utf8(&path)?;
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

fn search(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["workspace", "query", "max_results"])?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, false)?;
    let query = required_str(object, "query")?;
    if query.is_empty() {
        return Err(invalid("query must not be empty"));
    }
    let max_results = positive_usize(object, "max_results", 50)?.min(200);
    let mut files = Vec::new();
    collect_files(&workspace, &workspace, &mut files, 4000);
    let mut matches = Vec::new();
    'outer: for file in files {
        let Ok(metadata) = fs::metadata(&file) else {
            continue;
        };
        if metadata.len() > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&file) else { continue };
        if bytes.iter().take(8192).any(|byte| *byte == 0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let rel = file.strip_prefix(&workspace).unwrap_or(&file);
        for (index, line) in text.lines().enumerate() {
            if let Some(column) = line.find(query) {
                matches.push(json!({
                    "path": rel.to_string_lossy().replace('\\', "/"),
                    "line": index + 1,
                    "column": line[..column].chars().count() + 1,
                    "preview": line.chars().take(240).collect::<String>()
                }));
                if matches.len() >= max_results {
                    break 'outer;
                }
            }
        }
    }
    Ok(json!({
        "query": query,
        "matches": matches,
        "truncated": matches.len() >= max_results
    }))
}

fn edit(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(
        object,
        &["workspace", "path", "old_text", "new_text", "replace_all"],
    )?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, true)?;
    let (path, _) = jailed_path(&workspace, required_str(object, "path")?, false)?;
    if required_str(object, "path")?.trim().is_empty() {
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
    let current = read_utf8(&path)?;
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
    let relative = path
        .strip_prefix(&workspace)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    audit(
        ctx,
        &relative,
        "code.edit",
        &format!(
            "replacements={} bytes={}",
            if replace_all { matches } else { 1 },
            updated.len()
        ),
    );
    Ok(json!({
        "path": relative,
        "replacements": if replace_all { matches } else { 1 },
        "bytes": updated.len()
    }))
}

fn write(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["workspace", "path", "content", "overwrite"])?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, true)?;
    let relative_arg = required_str(object, "path")?;
    if relative_arg.trim().is_empty() {
        return Err(invalid("path must not be empty"));
    }
    let (path, existed) = jailed_path(&workspace, relative_arg, true)?;
    if existed
        && !object
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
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
    let relative = path
        .strip_prefix(&workspace)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    audit(
        ctx,
        &relative,
        if existed { "code.write" } else { "code.create" },
        &format!("bytes={}", content.len()),
    );
    Ok(json!({
        "path": relative,
        "created": !existed,
        "bytes": content.len()
    }))
}

fn diff(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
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

fn atomic_write(path: &Path, bytes: &[u8]) -> AgentResult<()> {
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

fn audit(ctx: &mut CompanyPermissionContext, path: &str, action: &str, detail: &str) {
    let target = format!("workspace:{path}");
    let _ = ctx.permissions.record_audit(
        &ctx.actor,
        &target,
        action,
        Some(capabilities::DEVELOPER_FS_WRITE),
        Some(detail),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_reject_parent_and_absolute() {
        assert!(safe_relative("../secret").is_err());
        assert!(safe_relative("/etc/passwd").is_err());
        assert!(safe_relative("src/lib.rs").is_ok());
    }

    #[test]
    fn walk_collects_nested_files_and_skips_target() {
        let dir = std::env::temp_dir().join(format!(
            "graphite-code-tool-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join("src/lib.rs"), "hello").unwrap();
        fs::write(dir.join("target/out"), "skip").unwrap();
        let mut files = Vec::new();
        collect_files(&dir, &dir, &mut files, 100);
        let names: Vec<String> = files
            .iter()
            .map(|path| {
                path.strip_prefix(&dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, vec!["src/lib.rs"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn atomic_write_replaces_existing_file() {
        let dir = std::env::temp_dir().join(format!(
            "graphite-code-write-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        fs::write(&path, "old").unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        let _ = fs::remove_dir_all(dir);
    }
}
