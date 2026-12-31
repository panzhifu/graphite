//! Native programming tools restricted to registered project workspaces.
//!
//! Both registered active project roots and linked worktrees are writable
//! project directories. Edits and writes enforce read-before-write and version
//! freshness per agent session.

mod files;
mod ledger;
mod observe;
mod patch;
mod sandbox;
mod search;
mod workspace;

#[cfg(test)]
mod tests;

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall, schema_for_type};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::developer_output::{
    ApplyPatchOutput, CodeSearchOutput, FileEditOutput, FileListOutput, FileReadOutput,
    FileWriteOutput, WorkspaceDiffOutput,
};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

fn serialize_output<T: Serialize>(name: &str, value: T) -> AgentResult<Value> {
    serde_json::to_value(value).map_err(|error| AgentError::ToolFailed {
        name: name.to_owned(),
        message: format!("serialize tool output: {error}"),
    })
}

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
                "List files under a registered project root or linked worktree; read-only, path-jailed, ignores build/VCS directories."
            }
            Self::Read => {
                "Read a UTF-8 file with line numbers using offset/limit (max 500 lines and 256 KiB per call, 2000 chars per line); streams large files, returns file_hash and read ranges, and records the observed version for later edits."
            }
            Self::Search => {
                "Search files with a regular expression (literal=true for text); supports context lines and spills the full match list when truncated."
            }
            Self::Edit => {
                "Replace exact text in an existing file read earlier in this session; fails if changed externally, and old_text must match once unless replace_all=true."
            }
            Self::Write => {
                "Create or overwrite a UTF-8 file (parents created); existing files must have been read in this session and require overwrite=true."
            }
            Self::Diff => {
                "Return the working-tree diff (branch, changed files, additions/deletions, patch) for a registered project root or linked worktree."
            }
            Self::ApplyPatch => {
                "Apply a Codex-style multi-file patch (*** Begin Patch ... with Add/Update/Delete/Move File); files must be read earlier in this session and unchanged; all ops are preflighted."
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
                    "offset": {"type": "integer", "minimum": 1, "description": "1-based first line to return; defaults to 1."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 500, "description": "Maximum lines to return; defaults to 500."},
                    "reason": {"type": "string", "description": "Optional short reason for reading this range; recorded in the read ledger."}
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

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum CodeArgs {
    List(CodeListArgs),
    Read(CodeReadArgs),
    Search(CodeSearchArgs),
    Edit(CodeEditArgs),
    Write(CodeWriteArgs),
    Diff(CodeDiffArgs),
    ApplyPatch(CodeApplyPatchArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeListArgs {
    #[schemars(description = "Registered project root path or linked worktree path.")]
    pub workspace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 6))]
    pub depth: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeReadArgs {
    pub workspace: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeSearchArgs {
    pub workspace: String,
    pub pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub literal: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_case: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 5))]
    pub context: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 200))]
    pub max_results: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeEditArgs {
    pub workspace: String,
    pub path: String,
    pub old_text: String,
    pub new_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_all: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeWriteArgs {
    pub workspace: String,
    pub path: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeDiffArgs {
    pub workspace: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeApplyPatchArgs {
    pub workspace: String,
    pub patch: String,
}

impl Tool<CompanyPermissionContext> for CodeTool {
    type Args = CodeArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        self.op.parameters()
    }

    fn risk(&self) -> ToolRisk {
        self.op.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: match self.op {
                CodeOp::List => schema_for_type::<FileListOutput>(),
                CodeOp::Read => schema_for_type::<FileReadOutput>(),
                CodeOp::Search => schema_for_type::<CodeSearchOutput>(),
                CodeOp::Edit => schema_for_type::<FileEditOutput>(),
                CodeOp::Write => schema_for_type::<FileWriteOutput>(),
                CodeOp::Diff => schema_for_type::<WorkspaceDiffOutput>(),
                CodeOp::ApplyPatch => schema_for_type::<ApplyPatchOutput>(),
            },
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<CodeArgs> {
        match self.op {
            CodeOp::List => serde_json::from_value::<CodeListArgs>(arguments)
                .map(CodeArgs::List)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            CodeOp::Read => serde_json::from_value::<CodeReadArgs>(arguments)
                .map(CodeArgs::Read)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            CodeOp::Search => serde_json::from_value::<CodeSearchArgs>(arguments)
                .map(CodeArgs::Search)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            CodeOp::Edit => serde_json::from_value::<CodeEditArgs>(arguments)
                .map(CodeArgs::Edit)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            CodeOp::Write => serde_json::from_value::<CodeWriteArgs>(arguments)
                .map(CodeArgs::Write)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            CodeOp::Diff => serde_json::from_value::<CodeDiffArgs>(arguments)
                .map(CodeArgs::Diff)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            CodeOp::ApplyPatch => serde_json::from_value::<CodeApplyPatchArgs>(arguments)
                .map(CodeArgs::ApplyPatch)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: CodeArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let session_id = call.session_id;
        let name = self.op.name();
        let value = match (self.op, args) {
            (CodeOp::List, CodeArgs::List(args)) => {
                serialize_output(name, files::list(ctx, &args)?)?
            }
            (CodeOp::Read, CodeArgs::Read(args)) => {
                serialize_output(name, files::read(ctx, session_id, &args)?)?
            }
            (CodeOp::Search, CodeArgs::Search(args)) => {
                serialize_output(name, search::search(ctx, &args)?)?
            }
            (CodeOp::Edit, CodeArgs::Edit(args)) => {
                serialize_output(name, files::edit(ctx, session_id, &args)?)?
            }
            (CodeOp::Write, CodeArgs::Write(args)) => {
                serialize_output(name, files::write(ctx, session_id, &args)?)?
            }
            (CodeOp::Diff, CodeArgs::Diff(args)) => {
                serialize_output(name, files::diff(ctx, &args)?)?
            }
            (CodeOp::ApplyPatch, CodeArgs::ApplyPatch(args)) => {
                serialize_output(name, patch::apply_patch(ctx, session_id, &args)?)?
            }
            _ => return Err(workspace::invalid("arguments do not match code operation")),
        };
        Ok(ToolOutput::json(value))
    }
}
