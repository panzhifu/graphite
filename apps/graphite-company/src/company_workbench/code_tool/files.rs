//! Read/list/edit/write/diff operations for the native filesystem tools.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
};

use sha2::{Digest, Sha256};

use pg_agent_core::AgentResult;
use pg_tool_runtime::file_locks;

use super::observe::{self, FileVersion, WriteIntent};
use super::sandbox;
use super::workspace::{
    MAX_LIST_ENTRIES, MAX_READ_BYTES, MAX_READ_LINE_CHARS, MAX_READ_LINES, MAX_WRITE_BYTES,
    atomic_write, audit, collect_entries, invalid, jailed_path, positive_usize, resolve_workspace,
};
use super::{CodeDiffArgs, CodeEditArgs, CodeListArgs, CodeReadArgs, CodeWriteArgs};
use crate::company_workbench::developer_output::{
    DiffFileOutput, FileEditOutput, FileListEntry, FileListOutput, FileReadOutput, FileWriteOutput,
    WorkspaceDiffOutput,
};
use crate::company_workbench::permission_tool::CompanyPermissionContext;
use pg_shell::SandboxMode;

pub(super) fn list(
    ctx: &CompanyPermissionContext,
    args: &CodeListArgs,
) -> AgentResult<FileListOutput> {
    let workspace = resolve_workspace(ctx, &args.workspace)?;
    let relative = args.path.as_deref().unwrap_or("");
    let (root, _) = jailed_path(&workspace, relative, false)?;
    if !root.is_dir() {
        return Err(invalid("path is not a directory"));
    }
    let depth = positive_usize(args.depth, "depth", 2)?.min(6);
    let mut entries: Vec<FileListEntry> = Vec::new();
    collect_entries(&workspace, &root, depth, &mut entries, MAX_LIST_ENTRIES);
    let truncated = entries.len() >= MAX_LIST_ENTRIES;
    Ok(FileListOutput {
        workspace: workspace.to_string_lossy().into_owned(),
        entries,
        truncated,
    })
}

fn read_utf8_versioned(path: &Path) -> AgentResult<(String, FileVersion)> {
    let metadata =
        fs::metadata(path).map_err(|error| invalid(format!("cannot stat file: {error}")))?;
    if !metadata.is_file() {
        return Err(invalid("path is not a regular file"));
    }
    if metadata.len() > MAX_READ_BYTES as u64 {
        return Err(invalid(format!(
            "file too large ({} bytes > {MAX_READ_BYTES} bytes)",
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

fn sha256_hex(hasher: Sha256) -> String {
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

struct ReadWindow {
    file_hash: String,
    total_lines: usize,
    start_line: usize,
    end_line: usize,
    truncated: bool,
    next_offset: Option<usize>,
    content: String,
}

fn read_window(path: &Path, start: usize, limit: usize) -> AgentResult<(ReadWindow, FileVersion)> {
    let metadata =
        fs::metadata(path).map_err(|error| invalid(format!("cannot stat file: {error}")))?;
    if !metadata.is_file() {
        return Err(invalid("path is not a regular file"));
    }
    let version = FileVersion::from_metadata(&metadata);
    let file =
        fs::File::open(path).map_err(|error| invalid(format!("cannot read file: {error}")))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = Vec::new();
    let mut total_lines = 0usize;
    let mut end_line = 0usize;
    let mut content = String::new();
    let mut capped_by_bytes = false;
    let last_requested = start.saturating_add(limit).saturating_sub(1);
    loop {
        buffer.clear();
        let read = reader
            .read_until(b'\n', &mut buffer)
            .map_err(|error| invalid(format!("cannot read file: {error}")))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer);
        total_lines += 1;
        let mut line_bytes = buffer.as_slice();
        if line_bytes.ends_with(b"\n") {
            line_bytes = &line_bytes[..line_bytes.len() - 1];
        }
        if line_bytes.ends_with(b"\r") {
            line_bytes = &line_bytes[..line_bytes.len() - 1];
        }
        if line_bytes.contains(&0) {
            return Err(invalid("binary file is not readable as UTF-8 text"));
        }
        let line =
            std::str::from_utf8(line_bytes).map_err(|_| invalid("file is not valid UTF-8"))?;
        if total_lines < start || total_lines > last_requested || capped_by_bytes {
            continue;
        }
        let line = if line.chars().count() > MAX_READ_LINE_CHARS {
            let mut truncated: String = line.chars().take(MAX_READ_LINE_CHARS).collect();
            truncated.push_str(&format!(
                "... (line truncated to {MAX_READ_LINE_CHARS} chars)"
            ));
            truncated
        } else {
            line.to_owned()
        };
        let rendered = format!("{total_lines}\t{line}\n");
        if content.len().saturating_add(rendered.len()) > MAX_READ_BYTES {
            capped_by_bytes = true;
            continue;
        }
        content.push_str(&rendered);
        end_line = total_lines;
    }
    if start > total_lines && !(total_lines == 0 && start == 1) {
        return Err(invalid(format!(
            "offset {start} exceeds total_lines {total_lines}"
        )));
    }
    let truncated = end_line < total_lines;
    Ok((
        ReadWindow {
            file_hash: sha256_hex(hasher),
            total_lines,
            start_line: start,
            end_line,
            truncated,
            next_offset: truncated.then_some(end_line + 1),
            content,
        },
        version,
    ))
}

pub(super) fn read(
    ctx: &CompanyPermissionContext,
    session_id: &str,
    args: &CodeReadArgs,
) -> AgentResult<FileReadOutput> {
    let workspace = resolve_workspace(ctx, &args.workspace)?;
    let (path, _) = jailed_path(&workspace, &args.path, false)?;
    let start = args.offset.unwrap_or(1) as usize;
    if start == 0 {
        return Err(invalid("offset must be a positive integer"));
    }
    let limit = args.limit.unwrap_or(MAX_READ_LINES as u64) as usize;
    if limit == 0 {
        return Err(invalid("limit must be a positive integer"));
    }
    if limit > MAX_READ_LINES {
        return Err(invalid(format!(
            "limit must be less than or equal to {MAX_READ_LINES}"
        )));
    }
    let _lock = file_locks().lock_path_blocking(&path);
    let (window, version) = read_window(&path, start, limit)?;
    observe::record_present(session_id, &path, version);
    let record = super::ledger::record_read(
        session_id,
        &path,
        version,
        &window.file_hash,
        window.start_line,
        window.end_line,
    );
    let reason = args
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(200).collect::<String>());
    let relative = path
        .strip_prefix(&workspace)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    Ok(FileReadOutput {
        path: relative,
        workspace: workspace.to_string_lossy().into_owned(),
        total_lines: window.total_lines,
        start_line: window.start_line,
        end_line: window.end_line,
        truncated: window.truncated,
        next_offset: window.next_offset,
        file_hash: window.file_hash,
        already_read: record.already_read,
        read_ranges: record.read_ranges,
        reason,
        content: window.content,
    })
}

pub(super) fn edit(
    ctx: &mut CompanyPermissionContext,
    session_id: &str,
    args: &CodeEditArgs,
) -> AgentResult<FileEditOutput> {
    if sandbox::current_mode(ctx, session_id) == SandboxMode::ReadOnly {
        return Err(sandbox::denied("read-only mode forbids file edits"));
    }
    let workspace = resolve_workspace(ctx, &args.workspace)?;
    let relative = &args.path;
    if relative.trim().is_empty() {
        return Err(invalid("path must not be empty"));
    }
    let old_text = &args.old_text;
    if old_text.is_empty() {
        return Err(invalid("old_text must not be empty"));
    }
    let new_text = &args.new_text;
    let replace_all = args.replace_all.unwrap_or(false);
    let (path, _) = jailed_path(&workspace, relative, false)?;
    let _lock = file_locks().lock_path_blocking(&path);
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
    Ok(FileEditOutput {
        path: relative,
        replacements,
        bytes: updated.len(),
    })
}

pub(super) fn write(
    ctx: &mut CompanyPermissionContext,
    session_id: &str,
    args: &CodeWriteArgs,
) -> AgentResult<FileWriteOutput> {
    if sandbox::current_mode(ctx, session_id) == SandboxMode::ReadOnly {
        return Err(sandbox::denied("read-only mode forbids file writes"));
    }
    let workspace = resolve_workspace(ctx, &args.workspace)?;
    let relative_arg = &args.path;
    if relative_arg.trim().is_empty() {
        return Err(invalid("path must not be empty"));
    }
    let (path, _) = jailed_path(&workspace, relative_arg, true)?;
    let _lock = file_locks().lock_path_blocking(&path);
    let intent = observe::write_intent(session_id, &path)?;
    let overwrite = args.overwrite.unwrap_or(false);
    if intent == WriteIntent::Replace && !overwrite {
        return Err(invalid("file exists; pass overwrite=true to replace it"));
    }
    let content = &args.content;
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
    Ok(FileWriteOutput {
        path: relative,
        created,
        bytes: content.len(),
    })
}

pub(super) fn diff(
    ctx: &CompanyPermissionContext,
    args: &CodeDiffArgs,
) -> AgentResult<WorkspaceDiffOutput> {
    let workspace = resolve_workspace(ctx, &args.workspace)?;
    let repo = pg_worktree::WorktreeRepo::open(&workspace)
        .map_err(|error| invalid(format!("not a git repository: {error}")))?;
    let diff = repo
        .working_diff()
        .map_err(|error| invalid(format!("git diff failed: {error}")))?;
    let files: Vec<DiffFileOutput> = diff
        .files
        .iter()
        .take(100)
        .map(|file| DiffFileOutput {
            status: file.status.clone(),
            path: file.path.clone(),
            binary: file.binary,
            additions: file.additions,
            deletions: file.deletions,
            patch: file.patch.chars().take(20_000).collect(),
        })
        .collect();
    let truncated = diff.files.len() > 100;
    Ok(WorkspaceDiffOutput {
        workspace: workspace.to_string_lossy().into_owned(),
        branch: diff.branch,
        files,
        truncated,
    })
}
