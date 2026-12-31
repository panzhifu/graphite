//! Typed JSON output contracts for native `developer.*` tools.
//!
//! Each type is the single source of truth for both the runtime output schema
//! (`Tool::output`) and host consumers: producers serialize these values and
//! the chat tool card deserializes the same shapes for structured rendering.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileListKind {
    Dir,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileListEntry {
    pub path: String,
    pub kind: FileListKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileListOutput {
    pub workspace: String,
    pub entries: Vec<FileListEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileReadOutput {
    pub path: String,
    #[serde(default)]
    pub workspace: String,
    pub total_lines: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
    #[serde(default)]
    pub file_hash: String,
    #[serde(default)]
    pub already_read: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_ranges: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SearchContextLine {
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SearchMatchOutput {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_before: Option<Vec<SearchContextLine>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_after: Option<Vec<SearchContextLine>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CodeSearchOutput {
    pub pattern: String,
    pub matches: Vec<SearchMatchOutput>,
    pub truncated: bool,
    pub full_results_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileEditOutput {
    pub path: String,
    pub replacements: usize,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileWriteOutput {
    pub path: String,
    pub created: bool,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffFileOutput {
    pub status: String,
    pub path: String,
    pub binary: bool,
    pub additions: usize,
    pub deletions: usize,
    pub patch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceDiffOutput {
    pub workspace: String,
    pub branch: String,
    pub files: Vec<DiffFileOutput>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PatchOperationOutput {
    pub index: usize,
    pub kind: String,
    pub path: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApplyPatchOutput {
    pub applied: bool,
    pub operations: Vec<PatchOperationOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandDiagnosis {
    pub kind: String,
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ShellCommandOutput {
    pub exit_code: Option<i32>,
    pub output: String,
    pub truncated: bool,
    pub full_output_path: Option<String>,
    pub wall_time_seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnosis: Option<CommandDiagnosis>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShellBackgroundOutput {
    pub job_id: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ShellToolOutput {
    Command(ShellCommandOutput),
    Background(ShellBackgroundOutput),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobStatusOutput {
    pub job_id: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub truncated: bool,
    pub full_output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnosis: Option<CommandDiagnosis>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobSummaryOutput {
    pub job_id: String,
    pub command: String,
    pub cwd: String,
    pub status: String,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobListOutput {
    pub jobs: Vec<JobSummaryOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobKillOutput {
    pub job_id: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalOpenOutput {
    pub terminal_id: String,
    pub shell: String,
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalSendOutput {
    pub terminal_id: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub truncated: bool,
    pub full_output_path: Option<String>,
    pub wall_time_seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalCloseOutput {
    pub terminal_id: String,
    pub closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalInfoOutput {
    pub terminal_id: String,
    pub shell: String,
    pub cwd: String,
    pub commands: u64,
    pub exited: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalListOutput {
    pub terminals: Vec<TerminalInfoOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SandboxGetOutput {
    pub mode: String,
    pub backend: String,
    pub default_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SandboxSetOutput {
    pub mode: String,
    pub backend: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeInfoOutput {
    pub repo_root: String,
    pub path: String,
    pub branch: String,
    pub base_branch: String,
    pub base_commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeListOutput {
    pub worktrees: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeChangedFile {
    pub status: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeReviewOutput {
    pub worktree: WorktreeInfoOutput,
    pub head_commit: String,
    pub changed_files: Vec<WorktreeChangedFile>,
    pub diff_stat: String,
    pub patch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeMergedOutput {
    pub outcome: String,
    pub commit: String,
    pub worktree_removed: bool,
    pub branch_deleted: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeConflictOutput {
    pub outcome: String,
    pub message: String,
    pub worktree_kept: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeDiscardOutput {
    pub outcome: String,
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum WorktreeOutput {
    Create(WorktreeInfoOutput),
    List(WorktreeListOutput),
    Review(WorktreeReviewOutput),
    Merged(WorktreeMergedOutput),
    Conflict(WorktreeConflictOutput),
    Discard(WorktreeDiscardOutput),
}
