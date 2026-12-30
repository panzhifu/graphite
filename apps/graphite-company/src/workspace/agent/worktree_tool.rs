//! `developer.worktree` tool: isolated Git worktree lifecycle and
//! review/merge/discard flow for developer tasks.

use crate::company_workbench::developer_output::{
    WorktreeChangedFile, WorktreeConflictOutput, WorktreeDiscardOutput, WorktreeInfoOutput,
    WorktreeListOutput, WorktreeMergedOutput, WorktreeOutput, WorktreeReviewOutput,
};
use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use pg_worktree::{MergeOptions, MergeOutcome, ReviewReport, Worktree, WorktreeRepo, task_branch};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const NAME: &str = "developer.worktree";

pub(crate) struct WorktreeTool;

impl WorktreeTool {
    pub(crate) fn new() -> Self {
        Self
    }

    fn run_typed(&self, args: &WorktreeArgs) -> AgentResult<String> {
        let action = args.action.trim();
        let repo_text = args.repo.trim();
        if repo_text.is_empty() {
            return Err(invalid("repo must be a non-empty string"));
        }
        let repo_path = PathBuf::from(repo_text);
        if !repo_path.is_absolute() {
            return Err(invalid("repo must be an absolute path"));
        }
        let repo = WorktreeRepo::open(&repo_path).map_err(map_error)?;
        match action {
            "create" => {
                let branch = branch_argument(args)?;
                let base_ref = clean_option(args.base_ref.as_deref());
                let root = match clean_option(args.worktree_root.as_deref()) {
                    Some(path) => PathBuf::from(path),
                    None => pg_config::FileConfigStore::default_directory()
                        .join("agent-company")
                        .join("worktrees"),
                };
                if !root.is_absolute() {
                    return Err(invalid("worktree_root must be an absolute path"));
                }
                let worktree = repo
                    .create_worktree(&root, &branch, base_ref)
                    .map_err(map_error)?;
                to_json_string(&worktree_json(&worktree))
            }
            "list" => {
                let paths = repo.list_worktrees().map_err(map_error)?;
                to_json_string(&WorktreeListOutput {
                    worktrees: paths
                        .into_iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect(),
                })
            }
            "review" | "prepare" | "merge" | "discard" => {
                let branch = clean_option(args.branch.as_deref())
                    .ok_or_else(|| invalid("branch must be a non-empty string"))?;
                let base = clean_option(args.base_ref.as_deref());
                let worktree = repo.find_worktree(branch, base).map_err(map_error)?;
                match action {
                    "review" => {
                        let report = repo.review(&worktree).map_err(map_error)?;
                        to_json_string(&report_json(&report))
                    }
                    "prepare" => {
                        let message = clean_option(args.message.as_deref())
                            .ok_or_else(|| invalid("message must be a non-empty string"))?;
                        let report = repo.prepare_review(&worktree, message).map_err(map_error)?;
                        to_json_string(&report_json(&report))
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
                        } => to_json_string(&WorktreeMergedOutput {
                            outcome: "merged".into(),
                            commit,
                            worktree_removed,
                            branch_deleted,
                            warnings,
                        }),
                        MergeOutcome::Conflict { message } => {
                            to_json_string(&WorktreeConflictOutput {
                                outcome: "conflict".into(),
                                message,
                                worktree_kept: true,
                            })
                        }
                    },
                    "discard" => {
                        repo.discard(&worktree).map_err(map_error)?;
                        to_json_string(&WorktreeDiscardOutput {
                            outcome: "discarded".into(),
                            branch: branch.to_owned(),
                        })
                    }
                    _ => unreachable!(),
                }
            }
            other => Err(invalid(&format!("unknown action: {other}"))),
        }
    }
}

fn clean_option(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn branch_argument(args: &WorktreeArgs) -> AgentResult<String> {
    if let Some(branch) = clean_option(args.branch.as_deref()) {
        return Ok(branch.to_owned());
    }
    let task_code = clean_option(args.task_code.as_deref())
        .ok_or_else(|| invalid("task_code must be a non-empty string"))?;
    if !task_code
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(invalid("task_code contains invalid branch characters"));
    }
    Ok(task_branch(task_code))
}

fn to_json_string<T: Serialize>(value: &T) -> AgentResult<String> {
    serde_json::to_string(value).map_err(|error| AgentError::ToolFailed {
        name: NAME.to_owned(),
        message: format!("serialize tool output: {error}"),
    })
}

fn worktree_json(worktree: &Worktree) -> WorktreeInfoOutput {
    WorktreeInfoOutput {
        repo_root: worktree.repo_root.to_string_lossy().into_owned(),
        path: worktree.path.to_string_lossy().into_owned(),
        branch: worktree.branch.clone(),
        base_branch: worktree.base_branch.clone(),
        base_commit: worktree.base_commit.clone(),
    }
}

fn report_json(report: &ReviewReport) -> WorktreeReviewOutput {
    WorktreeReviewOutput {
        worktree: worktree_json(&report.worktree),
        head_commit: report.head_commit.clone(),
        changed_files: report
            .changed_files
            .iter()
            .map(|file| WorktreeChangedFile {
                status: file.status.clone(),
                path: file.path.clone(),
            })
            .collect(),
        diff_stat: report.diff_stat.clone(),
        patch: report.patch.clone(),
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("{NAME}: {message}"))
}

fn map_error(error: pg_worktree::WorktreeError) -> AgentError {
    AgentError::ToolFailed {
        name: NAME.into(),
        message: error.to_string(),
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorktreeArgs {
    #[schemars(description = "create, list, review, prepare, merge or discard")]
    pub action: String,
    #[schemars(description = "Absolute path of the Git repository.")]
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Task worktree branch (e.g. company/TSK-0001).")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Alternative to branch on create: builds company/<task_code>.")]
    pub task_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_root: Option<String>,
}

impl<C> Tool<C> for WorktreeTool {
    type Args = WorktreeArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Manage an isolated Git worktree for a developer task. Actions: create, list, review, prepare, merge (approval), discard.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Shell
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("developer.worktree").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: pg_tool_runtime::schema_for_type::<WorktreeOutput>(),
        }
    }

    fn execute(
        &self,
        _ctx: &mut C,
        _call: &ToolCall<'_>,
        args: WorktreeArgs,
    ) -> AgentResult<ToolOutput> {
        self.run_typed(&args).map(ToolOutput::Text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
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
            .run_typed(&WorktreeArgs {
                action: "create".into(),
                repo: root.to_string_lossy().into_owned(),
                task_code: Some("TSK-100".into()),
                worktree_root: Some(worktrees.to_string_lossy().into_owned()),
                ..Default::default()
            })
            .unwrap();
        let created: Value = serde_json::from_str(&created).unwrap();
        let path = PathBuf::from(created["path"].as_str().unwrap());
        std::fs::write(path.join("file.txt"), "changed\n").unwrap();
        let reviewed = tool
            .run_typed(&WorktreeArgs {
                action: "review".into(),
                repo: root.to_string_lossy().into_owned(),
                branch: Some("company/TSK-100".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(reviewed.contains("file.txt"));
        let prepared = tool
            .run_typed(&WorktreeArgs {
                action: "prepare".into(),
                repo: root.to_string_lossy().into_owned(),
                branch: Some("company/TSK-100".into()),
                message: Some("task 100".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(prepared.contains("+changed"));
        let merged = tool
            .run_typed(&WorktreeArgs {
                action: "merge".into(),
                repo: root.to_string_lossy().into_owned(),
                branch: Some("company/TSK-100".into()),
                ..Default::default()
            })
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
            tool.run_typed(&WorktreeArgs {
                action: "create".into(),
                repo: "relative".into(),
                ..Default::default()
            }),
            Err(AgentError::InvalidArguments(_))
        ));
        let (dir, root) = repo();
        let _ = dir;
        assert!(matches!(
            tool.run_typed(&WorktreeArgs {
                action: "unknown".into(),
                repo: root.to_string_lossy().into_owned(),
                ..Default::default()
            }),
            Err(AgentError::InvalidArguments(_))
        ));
    }
}
