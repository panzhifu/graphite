//! `developer.worktree` tool: isolated Git worktree lifecycle and
//! review/merge/discard flow for developer tasks.

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use pg_worktree::{MergeOptions, MergeOutcome, ReviewReport, Worktree, WorktreeRepo, task_branch};
use serde_json::{Value, json};
use std::path::PathBuf;

const NAME: &str = "developer.worktree";

pub(crate) struct WorktreeTool;

impl WorktreeTool {
    pub(crate) fn new() -> Self {
        Self
    }

    fn run(&self, arguments: &Value) -> AgentResult<String> {
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "action"
                    | "repo"
                    | "branch"
                    | "task_code"
                    | "base_ref"
                    | "message"
                    | "worktree_root"
            ) {
                return Err(invalid("unexpected argument field"));
            }
        }
        let action = object
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("action must be a string"))?;
        let repo_path = PathBuf::from(required_string(object, "repo")?);
        if !repo_path.is_absolute() {
            return Err(invalid("repo must be an absolute path"));
        }
        let repo = WorktreeRepo::open(&repo_path).map_err(map_error)?;
        match action {
            "create" => {
                let branch = branch_argument(object)?;
                let base_ref = optional_string(object, "base_ref")?;
                let root = match optional_string(object, "worktree_root")? {
                    Some(path) => PathBuf::from(path),
                    None => pg_config::FileConfigStore::default_directory()
                        .join("agent-company")
                        .join("worktrees"),
                };
                if !root.is_absolute() {
                    return Err(invalid("worktree_root must be an absolute path"));
                }
                let worktree = repo
                    .create_worktree(&root, &branch, base_ref.as_deref())
                    .map_err(map_error)?;
                Ok(worktree_json(&worktree).to_string())
            }
            "list" => {
                let paths = repo.list_worktrees().map_err(map_error)?;
                Ok(json!({
                    "worktrees": paths
                        .into_iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                })
                .to_string())
            }
            "review" | "prepare" | "merge" | "discard" => {
                let branch = required_string(object, "branch")?;
                let base = optional_string(object, "base_ref")?;
                let worktree = repo
                    .find_worktree(&branch, base.as_deref())
                    .map_err(map_error)?;
                match action {
                    "review" => {
                        let report = repo.review(&worktree).map_err(map_error)?;
                        Ok(report_json(&report).to_string())
                    }
                    "prepare" => {
                        let message = required_string(object, "message")?;
                        let report = repo
                            .prepare_review(&worktree, &message)
                            .map_err(map_error)?;
                        Ok(report_json(&report).to_string())
                    }
                    "merge" => match repo
                        .merge(&worktree, &MergeOptions::default())
                        .map_err(map_error)?
                    {
                        MergeOutcome::Merged {
                            commit,
                            worktree_removed,
                            branch_deleted,
                            warnings,
                        } => Ok(json!({
                            "outcome": "merged",
                            "commit": commit,
                            "worktree_removed": worktree_removed,
                            "branch_deleted": branch_deleted,
                            "warnings": warnings,
                        })
                        .to_string()),
                        MergeOutcome::Conflict { message } => Ok(json!({
                            "outcome": "conflict",
                            "message": message,
                            "worktree_kept": true,
                        })
                        .to_string()),
                    },
                    "discard" => {
                        repo.discard(&worktree).map_err(map_error)?;
                        Ok(json!({"outcome": "discarded", "branch": branch}).to_string())
                    }
                    _ => unreachable!(),
                }
            }
            other => Err(invalid(&format!("unknown action: {other}"))),
        }
    }
}

fn worktree_json(worktree: &Worktree) -> Value {
    json!({
        "repo_root": worktree.repo_root.to_string_lossy(),
        "path": worktree.path.to_string_lossy(),
        "branch": worktree.branch,
        "base_branch": worktree.base_branch,
        "base_commit": worktree.base_commit,
    })
}

fn report_json(report: &ReviewReport) -> Value {
    json!({
        "worktree": worktree_json(&report.worktree),
        "head_commit": report.head_commit,
        "changed_files": report
            .changed_files
            .iter()
            .map(|file| json!({"status": file.status, "path": file.path}))
            .collect::<Vec<_>>(),
        "diff_stat": report.diff_stat,
        "patch": report.patch,
    })
}

fn branch_argument(object: &serde_json::Map<String, Value>) -> AgentResult<String> {
    if let Some(branch) = optional_string(object, "branch")? {
        return Ok(branch);
    }
    let task_code = required_string(object, "task_code")?;
    if !task_code
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(invalid("task_code contains invalid branch characters"));
    }
    Ok(task_branch(&task_code))
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("{NAME}: {message}"))
}

fn required_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<String, AgentError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn optional_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, AgentError> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.trim().to_owned())),
        Some(_) => Err(invalid(&format!("{key} must be a non-empty string"))),
    }
}

fn map_error(error: pg_worktree::WorktreeError) -> AgentError {
    AgentError::ToolFailed {
        name: NAME.into(),
        message: error.to_string(),
    }
}

impl<C> Tool<C> for WorktreeTool {
    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("developer.worktree").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: "Manage an isolated Git worktree for a developer task. Actions: create, list, review, prepare (commit all changes for review), merge (only after user approval), discard. Requires approval."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["create", "list", "review", "prepare", "merge", "discard"]},
                    "repo": {"type": "string", "description": "Absolute path of the Git repository."},
                    "branch": {"type": "string", "description": "Task worktree branch (e.g. company/TSK-0001)."},
                    "task_code": {"type": "string", "description": "Alternative to branch on create: builds company/<task_code>."},
                    "base_ref": {"type": "string", "description": "Optional base branch/ref; defaults to current branch."},
                    "message": {"type": "string", "description": "Commit message for prepare."},
                    "worktree_root": {"type": "string", "description": "Optional absolute parent directory for created worktrees."}
                },
                "required": ["action", "repo"],
                "additionalProperties": false
            }),
            risk: ToolRisk::Shell,
        }
    }

    fn execute(
        &self,
        _ctx: &mut C,
        _call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        self.run(arguments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
    }

    fn repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "user.name", "Test"]);
        git(&root, &["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("file.txt"), "base\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "init"]);
        (dir, root)
    }

    #[test]
    fn create_prepare_merge_flow_through_tool() {
        let (dir, root) = repo();
        let worktrees = dir.path().join("worktrees");
        let tool = WorktreeTool::new();
        let created = tool
            .run(&json!({
                "action": "create",
                "repo": root,
                "task_code": "TSK-100",
                "worktree_root": worktrees
            }))
            .unwrap();
        let created: Value = serde_json::from_str(&created).unwrap();
        let path = PathBuf::from(created["path"].as_str().unwrap());
        std::fs::write(path.join("file.txt"), "changed\n").unwrap();
        let reviewed = tool
            .run(&json!({
                "action": "review",
                "repo": root,
                "branch": "company/TSK-100"
            }))
            .unwrap();
        assert!(reviewed.contains("file.txt"));
        let prepared = tool
            .run(&json!({
                "action": "prepare",
                "repo": root,
                "branch": "company/TSK-100",
                "message": "task 100"
            }))
            .unwrap();
        assert!(prepared.contains("+changed"));
        let merged = tool
            .run(&json!({
                "action": "merge",
                "repo": root,
                "branch": "company/TSK-100"
            }))
            .unwrap();
        assert!(merged.contains("\"outcome\":\"merged\""));
        assert_eq!(
            std::fs::read_to_string(root.join("file.txt")).unwrap(),
            "changed\n"
        );
    }

    #[test]
    fn rejects_bad_action_and_relative_repo() {
        let tool = WorktreeTool::new();
        assert!(matches!(
            tool.run(&json!({"action": "create", "repo": "relative"})),
            Err(AgentError::InvalidArguments(_))
        ));
        let (dir, root) = repo();
        let _ = dir;
        assert!(matches!(
            tool.run(&json!({"action": "unknown", "repo": root})),
            Err(AgentError::InvalidArguments(_))
        ));
    }
}
