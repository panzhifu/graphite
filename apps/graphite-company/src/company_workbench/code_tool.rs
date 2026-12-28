//! Native programming tools restricted to registered project workspaces.
//!
//! Both registered active project roots and linked worktrees are writable
//! project directories. Edits and writes enforce read-before-write and version
//! freshness per agent session.

mod files;
mod observe;
mod patch;
mod sandbox;
mod search;
mod workspace;

#[cfg(test)]
mod tests;

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub(crate) use observe::clear_session;
pub(crate) use sandbox::{current_mode, denied as sandbox_denied};
pub(crate) use workspace::{jailed_path, resolve_workspace};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeOp {
    List,
    Read,
    Search,
    Edit,
    Write,
    Diff,
    ApplyPatch,
}

impl CodeOp {
    pub const ALL: [Self; 7] = [
        Self::List,
        Self::Read,
        Self::Search,
        Self::Edit,
        Self::Write,
        Self::Diff,
        Self::ApplyPatch,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::List => "developer.file.list",
            Self::Read => "developer.file.read",
            Self::Search => "developer.code.search",
            Self::Edit => "developer.file.edit",
            Self::Write => "developer.file.write",
            Self::Diff => "developer.workspace.diff",
            Self::ApplyPatch => "developer.apply_patch",
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Edit | Self::Write | Self::ApplyPatch => ToolRisk::Write,
            _ => ToolRisk::ReadOnly,
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Edit | Self::Write | Self::ApplyPatch => capabilities::DEVELOPER_FS_WRITE,
            _ => capabilities::DEVELOPER_FS_READ,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::List => {
                "List files under a registered project root or linked worktree. Read-only, path-jailed, ignores build/VCS directories. Requires developer.fs.read."
            }
            Self::Read => {
                "Read a UTF-8 text file from a registered project root or linked worktree with line numbers (start_line/end_line, max 500 lines, 256 KiB). Reading records the observed version for later edits. Requires developer.fs.read."
            }
            Self::Search => {
                "Search file contents with a regular expression (or literal text when literal=true) across a registered project root or linked worktree; supports context lines and spills the full match list to a file when truncated. Requires developer.fs.read."
            }
            Self::Edit => {
                "Replace exact text in an existing file inside a registered project root or linked worktree. The file must have been read in this session and be unchanged since then. Fails unless old_text matches exactly once unless replace_all=true. Requires developer.fs.write."
            }
            Self::Write => {
                "Create or overwrite a UTF-8 file inside a registered project root or linked worktree; parent directories are created. Existing files must have been read in this session and require overwrite=true. Requires developer.fs.write."
            }
            Self::Diff => {
                "Return the working-tree diff (branch, changed files, additions/deletions, patch) for a registered project root or linked worktree. Requires developer.fs.read."
            }
            Self::ApplyPatch => {
                "Apply a Codex-style multi-file patch (`*** Begin Patch` ... `*** End Patch` with Add/Update/Delete/Move File) inside a registered project root or linked worktree. Modified or deleted files must have been read in this session and be unchanged; all operations are preflighted before any write. Requires developer.fs.write."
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
                    "pattern": {"type": "string", "description": "Regular expression, or literal text when literal=true."},
                    "literal": {"type": "boolean", "description": "Treat pattern as literal text. Defaults to false."},
                    "ignore_case": {"type": "boolean", "description": "Case-insensitive search. Defaults to false."},
                    "context": {"type": "integer", "minimum": 0, "maximum": 5, "description": "Lines of context before and after each match."},
                    "max_results": {"type": "integer", "minimum": 1, "maximum": 200}
                },
                "required": ["workspace", "pattern"],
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
            Self::ApplyPatch => json!({
                "type": "object",
                "properties": {
                    "workspace": workspace,
                    "patch": {"type": "string", "description": "Patch text starting with `*** Begin Patch` and ending with `*** End Patch`."}
                },
                "required": ["workspace", "patch"],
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
            .ok_or_else(|| workspace::invalid("arguments must be an object"))?;
        let session_id = call.session_id;
        let value = match self.op {
            CodeOp::List => files::list(ctx, object)?,
            CodeOp::Read => files::read(ctx, session_id, object)?,
            CodeOp::Search => search::search(ctx, object)?,
            CodeOp::Edit => files::edit(ctx, session_id, object)?,
            CodeOp::Write => files::write(ctx, session_id, object)?,
            CodeOp::Diff => files::diff(ctx, object)?,
            CodeOp::ApplyPatch => patch::apply_patch(ctx, session_id, object)?,
        };
        serde_json::to_string(&value)
            .map_err(|error| workspace::invalid(format!("serialize: {error}")))
    }
}
