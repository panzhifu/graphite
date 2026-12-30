//! Multi-file `developer.apply_patch` with Codex-style patch syntax, read-only
//! preflight and sequential commit with truthful partial reports.

use std::{fs, path::PathBuf};

use pg_agent_core::AgentResult;
use pg_tool_runtime::file_locks;

use super::CodeApplyPatchArgs;
use super::observe::{self, WriteIntent};
use super::sandbox;
use super::workspace::{atomic_write, audit, invalid, jailed_path, resolve_workspace};
use crate::company_workbench::developer_output::{ApplyPatchOutput, PatchOperationOutput};
use crate::company_workbench::permission_tool::CompanyPermissionContext;
use pg_shell::SandboxMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Add,
    Update,
    Delete,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}

#[derive(Clone, Debug)]
enum HunkLine {
    Context(String),
    Remove(String),
    Add(String),
}

#[derive(Clone, Debug)]
struct Hunk {
    line_no: usize,
    lines: Vec<HunkLine>,
}

#[derive(Clone, Debug)]
struct Op {
    kind: Kind,
    path: String,
    move_to: Option<String>,
    hunks: Vec<Hunk>,
    add_lines: Vec<String>,
    line_no: usize,
}

struct Plan {
    index: usize,
    kind: Kind,
    display: String,
    path: PathBuf,
    destination: Option<(PathBuf, String)>,
    content: Option<String>,
}

pub(super) fn apply_patch(
    ctx: &mut CompanyPermissionContext,
    session_id: &str,
    args: &CodeApplyPatchArgs,
) -> AgentResult<ApplyPatchOutput> {
    if sandbox::current_mode(ctx, session_id) == SandboxMode::ReadOnly {
        return Err(sandbox::denied("read-only mode forbids patch application"));
    }
    let workspace = resolve_workspace(ctx, &args.workspace)?;
    let ops = parse(&args.patch)?;
    if ops.is_empty() {
        return Err(invalid("PATCH_SYNTAX: patch contains no file operations"));
    }
    let _lock = file_locks().lock_exclusive_blocking();
    let plans = preflight(&workspace, session_id, &ops)?;
    commit(ctx, session_id, &plans)
}

fn syntax(line: usize, message: &str) -> pg_agent_core::AgentError {
    invalid(format!("PATCH_SYNTAX at line {line}: {message}"))
}

fn parse(patch: &str) -> AgentResult<Vec<Op>> {
    let lines: Vec<&str> = patch
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let first = lines.first().map(|line| line.trim()).unwrap_or_default();
    if first != "*** Begin Patch" {
        return Err(invalid(
            "PATCH_SYNTAX: patch must start with `*** Begin Patch`",
        ));
    }
    let Some(end) = lines
        .iter()
        .rposition(|line| line.trim() == "*** End Patch")
    else {
        return Err(invalid("PATCH_SYNTAX: patch is missing `*** End Patch`"));
    };
    let mut ops: Vec<Op> = Vec::new();
    let mut index = 1;
    while index < end {
        let line = lines[index];
        let line_no = index + 1;
        if line.trim().is_empty() {
            index += 1;
            continue;
        }
        if let Some(path) = line.strip_prefix("*** Add File: ") {
            let path = path.trim().to_owned();
            if path.is_empty() {
                return Err(syntax(line_no, "Add File path must not be empty"));
            }
            index += 1;
            let mut add_lines = Vec::new();
            while index < end && !lines[index].starts_with("*** ") {
                let Some(content) = lines[index].strip_prefix('+') else {
                    return Err(syntax(index + 1, "Add File lines must start with `+`"));
                };
                add_lines.push(content.to_owned());
                index += 1;
            }
            ops.push(Op {
                kind: Kind::Add,
                path,
                move_to: None,
                hunks: Vec::new(),
                add_lines,
                line_no,
            });
        } else if let Some(path) = line.strip_prefix("*** Delete File: ") {
            let path = path.trim().to_owned();
            if path.is_empty() {
                return Err(syntax(line_no, "Delete File path must not be empty"));
            }
            ops.push(Op {
                kind: Kind::Delete,
                path,
                move_to: None,
                hunks: Vec::new(),
                add_lines: Vec::new(),
                line_no,
            });
            index += 1;
        } else if let Some(path) = line.strip_prefix("*** Update File: ") {
            let path = path.trim().to_owned();
            if path.is_empty() {
                return Err(syntax(line_no, "Update File path must not be empty"));
            }
            index += 1;
            let mut move_to = None;
            if index < end
                && let Some(destination) = lines[index].strip_prefix("*** Move to: ")
            {
                let destination = destination.trim().to_owned();
                if destination.is_empty() {
                    return Err(syntax(index + 1, "Move to path must not be empty"));
                }
                move_to = Some(destination);
                index += 1;
            }
            let mut hunks: Vec<Hunk> = Vec::new();
            let mut current: Option<Hunk> = None;
            while index < end && !lines[index].starts_with("*** ") {
                let body = lines[index];
                if body.starts_with("@@") {
                    if let Some(hunk) = current.take() {
                        hunks.push(hunk);
                    }
                    current = Some(Hunk {
                        line_no: index + 1,
                        lines: Vec::new(),
                    });
                    index += 1;
                    continue;
                }
                let hunk = current.get_or_insert_with(|| Hunk {
                    line_no: index + 1,
                    lines: Vec::new(),
                });
                let parsed = match body.chars().next() {
                    None => HunkLine::Context(String::new()),
                    Some(' ') => HunkLine::Context(body[1..].to_owned()),
                    Some('-') => HunkLine::Remove(body[1..].to_owned()),
                    Some('+') => HunkLine::Add(body[1..].to_owned()),
                    _ => {
                        return Err(syntax(
                            index + 1,
                            "hunk lines must start with ` `, `-` or `+`",
                        ));
                    }
                };
                hunk.lines.push(parsed);
                index += 1;
            }
            if let Some(hunk) = current.take() {
                hunks.push(hunk);
            }
            ops.push(Op {
                kind: Kind::Update,
                path,
                move_to,
                hunks,
                add_lines: Vec::new(),
                line_no,
            });
        } else {
            return Err(syntax(line_no, "unknown patch directive"));
        }
    }
    Ok(ops)
}

fn preflight(workspace: &std::path::Path, session_id: &str, ops: &[Op]) -> AgentResult<Vec<Plan>> {
    let mut plans = Vec::new();
    let mut refusals: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (index, op) in ops.iter().enumerate() {
        let outcome = preflight_op(workspace, session_id, op, &mut seen);
        match outcome {
            Ok(plan) => plans.push(Plan { index, ..plan }),
            Err(error) => refusals.push(format!(
                "- {} {} (line {}): {error}",
                op.kind.name(),
                op.path,
                op.line_no
            )),
        }
    }
    if !refusals.is_empty() {
        return Err(invalid(format!(
            "patch refused before writing:\n{}",
            refusals.join("\n")
        )));
    }
    Ok(plans)
}

fn preflight_op(
    workspace: &std::path::Path,
    session_id: &str,
    op: &Op,
    seen: &mut Vec<String>,
) -> AgentResult<Plan> {
    let display = normalize_display(&op.path);
    if seen.contains(&display) {
        return Err(invalid("PATCH_SYNTAX: duplicate target path in patch"));
    }
    seen.push(display.clone());
    match op.kind {
        Kind::Add => {
            let (path, is_new) = jailed_path(workspace, &op.path, true)?;
            if !is_new {
                return Err(invalid("PATCH_TARGET_EXISTS: file already exists"));
            }
            if observe::write_intent(session_id, &path)? != WriteIntent::Create {
                return Err(invalid("PATCH_TARGET_EXISTS: file already exists"));
            }
            let content = if op.add_lines.is_empty() {
                String::new()
            } else {
                format!("{}\n", op.add_lines.join("\n"))
            };
            Ok(Plan {
                index: 0,
                kind: Kind::Add,
                display,
                path,
                destination: None,
                content: Some(content),
            })
        }
        Kind::Delete => {
            let (path, _) = jailed_path(workspace, &op.path, false)?;
            observe::require_present(session_id, &path, "patch")?;
            Ok(Plan {
                index: 0,
                kind: Kind::Delete,
                display,
                path,
                destination: None,
                content: None,
            })
        }
        Kind::Update => {
            let (path, _) = jailed_path(workspace, &op.path, false)?;
            observe::require_present(session_id, &path, "patch")?;
            let bytes =
                fs::read(&path).map_err(|error| invalid(format!("cannot read file: {error}")))?;
            if bytes.iter().take(8192).any(|byte| *byte == 0) {
                return Err(invalid("binary file cannot be patched as UTF-8 text"));
            }
            let content =
                String::from_utf8(bytes).map_err(|_| invalid("file is not valid UTF-8 text"))?;
            let updated = apply_hunks(&content, &op.hunks)?;
            let mut destination = None;
            if let Some(move_to) = &op.move_to {
                let destination_display = normalize_display(move_to);
                if seen.contains(&destination_display) {
                    return Err(invalid("PATCH_SYNTAX: duplicate target path in patch"));
                }
                seen.push(destination_display.clone());
                let (destination_path, is_new) = jailed_path(workspace, move_to, true)?;
                if destination_path == path || !is_new {
                    return Err(invalid("PATCH_TARGET_EXISTS: move destination exists"));
                }
                if observe::write_intent(session_id, &destination_path)? != WriteIntent::Create {
                    return Err(invalid("PATCH_TARGET_EXISTS: move destination exists"));
                }
                destination = Some((destination_path, destination_display));
            }
            Ok(Plan {
                index: 0,
                kind: Kind::Update,
                display,
                path,
                destination,
                content: Some(updated),
            })
        }
    }
}

fn normalize_display(path: &str) -> String {
    path.trim().replace('\\', "/")
}

fn apply_hunks(content: &str, hunks: &[Hunk]) -> AgentResult<String> {
    if hunks.is_empty() {
        return Err(invalid(
            "PATCH_SYNTAX: Update File requires at least one hunk",
        ));
    }
    let crlf = content.contains("\r\n");
    let normalized = content.replace("\r\n", "\n");
    let trailing_newline = normalized.ends_with('\n');
    let mut lines: Vec<String> = if normalized.is_empty() {
        Vec::new()
    } else {
        normalized
            .strip_suffix('\n')
            .unwrap_or(&normalized)
            .split('\n')
            .map(str::to_owned)
            .collect()
    };
    let mut cursor = 0usize;
    for hunk in hunks {
        let mut old_lines: Vec<String> = Vec::new();
        let mut new_lines: Vec<String> = Vec::new();
        let mut changed = false;
        for line in &hunk.lines {
            match line {
                HunkLine::Context(text) => {
                    old_lines.push(text.clone());
                    new_lines.push(text.clone());
                }
                HunkLine::Remove(text) => {
                    old_lines.push(text.clone());
                    changed = true;
                }
                HunkLine::Add(text) => {
                    new_lines.push(text.clone());
                    changed = true;
                }
            }
        }
        if !changed {
            return Err(invalid(format!(
                "PATCH_SYNTAX at line {}: hunk makes no changes",
                hunk.line_no
            )));
        }
        if old_lines.is_empty() {
            return Err(invalid(format!(
                "PATCH_SYNTAX at line {}: pure insertion hunk needs context lines",
                hunk.line_no
            )));
        }
        let max_start = lines.len().saturating_sub(old_lines.len());
        let found = (cursor..=max_start)
            .find(|start| &lines[*start..*start + old_lines.len()] == old_lines.as_slice());
        let Some(start) = found else {
            return Err(invalid(format!(
                "PATCH_MISMATCH at line {}: hunk did not match file content",
                hunk.line_no
            )));
        };
        lines.splice(start..start + old_lines.len(), new_lines.clone());
        cursor = start + new_lines.len();
    }
    let mut result = lines.join("\n");
    if trailing_newline && !result.is_empty() {
        result.push('\n');
    }
    if crlf {
        result = result.replace('\n', "\r\n");
    }
    Ok(result)
}

fn commit(
    ctx: &mut CompanyPermissionContext,
    session_id: &str,
    plans: &[Plan],
) -> AgentResult<ApplyPatchOutput> {
    let mut completed = Vec::new();
    for (position, plan) in plans.iter().enumerate() {
        let result = commit_one(ctx, session_id, plan);
        match result {
            Ok(()) => {
                completed.push(PatchOperationOutput {
                    index: plan.index,
                    kind: plan.kind.name().to_owned(),
                    path: plan.display.clone(),
                    status: "completed".to_owned(),
                    destination: plan
                        .destination
                        .as_ref()
                        .map(|(_, display)| display.clone()),
                });
            }
            Err(error) => {
                let skipped = plans.len() - position - 1;
                return Err(invalid(format!(
                    "patch failed at {} {}: {error}; completed={} skipped={skipped}",
                    plan.kind.name(),
                    plan.display,
                    completed.len()
                )));
            }
        }
    }
    Ok(ApplyPatchOutput {
        applied: true,
        operations: completed,
    })
}

fn commit_one(
    ctx: &mut CompanyPermissionContext,
    session_id: &str,
    plan: &Plan,
) -> AgentResult<()> {
    match plan.kind {
        Kind::Add => {
            let content = plan.content.as_deref().unwrap_or_default();
            write_parent_and_file(&plan.path, content)?;
            observe::refresh(session_id, &plan.path)?;
            audit(
                ctx,
                &plan.display,
                "code.patch.add",
                &format!("bytes={}", content.len()),
            );
        }
        Kind::Update => {
            let content = plan.content.as_deref().unwrap_or_default();
            if let Some((destination, destination_display)) = &plan.destination {
                write_parent_and_file(destination, content)?;
                fs::remove_file(&plan.path)
                    .map_err(|error| invalid(format!("cannot remove moved source: {error}")))?;
                observe::refresh(session_id, destination)?;
                observe::refresh(session_id, &plan.path)?;
                audit(
                    ctx,
                    destination_display,
                    "code.patch.move",
                    &format!("from={} bytes={}", plan.display, content.len()),
                );
            } else {
                atomic_write(&plan.path, content.as_bytes())?;
                observe::refresh(session_id, &plan.path)?;
                audit(
                    ctx,
                    &plan.display,
                    "code.patch.update",
                    &format!("bytes={}", content.len()),
                );
            }
        }
        Kind::Delete => {
            fs::remove_file(&plan.path)
                .map_err(|error| invalid(format!("cannot delete file: {error}")))?;
            observe::refresh(session_id, &plan.path)?;
            audit(ctx, &plan.display, "code.patch.delete", "deleted");
        }
    }
    Ok(())
}

fn write_parent_and_file(path: &std::path::Path, content: &str) -> AgentResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| invalid(format!("cannot create directory: {error}")))?;
    }
    atomic_write(path, content.as_bytes())
}
