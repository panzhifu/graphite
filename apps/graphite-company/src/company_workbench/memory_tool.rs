//! Employee long-term memory tools backed by the company overview memory
//! ledger and `pg-agent-core::Knowledge` retrieval. Agents may search readable
//! memories, propose pending memories, verify subordinate proposals, and
//! supersede/disable/forget/archive memories under destructive approval.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall, schema_for_type};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

#[path = "memory_tool_ops.rs"]
mod ops;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryOp {
    Query,
    Propose,
    Review,
    Supersede,
    Disable,
    Forget,
    Archive,
}

impl MemoryOp {
    pub const ALL: [Self; 7] = [
        Self::Query,
        Self::Propose,
        Self::Review,
        Self::Supersede,
        Self::Disable,
        Self::Forget,
        Self::Archive,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.memory.query",
            Self::Propose => "company.memory.propose",
            Self::Review => "company.memory.review",
            Self::Supersede => "company.memory.supersede",
            Self::Disable => "company.memory.disable",
            Self::Forget => "company.memory.forget",
            Self::Archive => "company.memory.archive",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query => capabilities::MEMORY_READ,
            Self::Propose => capabilities::MEMORY_PROPOSE,
            Self::Review => capabilities::MEMORY_VERIFY,
            Self::Supersede => capabilities::MEMORY_SUPERSEDE,
            Self::Disable => capabilities::MEMORY_DISABLE,
            Self::Forget => capabilities::MEMORY_FORGET,
            Self::Archive => capabilities::MEMORY_ARCHIVE,
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query => ToolRisk::ReadOnly,
            Self::Propose | Self::Review => ToolRisk::Write,
            Self::Supersede | Self::Disable | Self::Forget | Self::Archive => ToolRisk::Destructive,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "Search or inspect an employee's long-term memories. Verified active memories are ranked with the framework Knowledge retrieval; pending, disabled and archived memories are not injected into conversations. Querying another employee requires department or boss read authority."
            }
            Self::Propose => {
                "Propose a new long-term memory (project, module, summary, evidence) for the current employee or a subordinate. The entry is saved as pending and requires a supervisor or human to verify it before it can be recalled."
            }
            Self::Review => {
                "Verify a subordinate employee's pending memory by memory_id. Requires company.memory.verify and cannot verify one's own memory. Verified memories become eligible for Knowledge recall."
            }
            Self::Supersede => {
                "Replace an old verified memory with another verified memory of the same employee, project and module. The old record is kept as superseded history and stops being recalled. Requires company.memory.supersede and supervisor authority; asks the user for approval."
            }
            Self::Disable => {
                "Soft-disable a verified memory so it is retained but no longer recalled, or re-enable a disabled memory (action=disable|enable). Requires company.memory.disable and supervisor authority; asks the user for approval."
            }
            Self::Forget => {
                "Permanently delete one memory from the employee ledger. This cannot be undone. Requires company.memory.forget and supervisor authority; asks the user for approval."
            }
            Self::Archive => {
                "Archive, restore or purge project memories company-wide (action=archive|restore|purge). Archiving pauses recall for every employee in the project; purge permanently deletes archived project memories. Requires company.memory.archive; asks the user for approval."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["search", "get"]},
                    "employee_id": {"type": "string", "description": "Optional target employee id; defaults to the calling employee."},
                    "query": {"type": "string", "description": "Search text ranked by the Knowledge retrieval layer."},
                    "project": {"type": "string", "description": "Optional project filter."},
                    "module": {"type": "string", "description": "Optional module filter."},
                    "status": {"type": "string", "enum": ["verified", "pending", "disabled", "all"], "description": "Status filter for search; defaults to verified."},
                    "memory_id": {"type": "integer", "minimum": 1, "description": "Memory id for action=get."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            Self::Propose => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string", "description": "Optional target employee id; defaults to the calling employee."},
                    "project": {"type": "string"},
                    "module": {"type": "string"},
                    "summary": {"type": "string", "description": "Concise verified conclusion to remember."},
                    "evidence": {"type": "string", "description": "Supporting evidence or source reference."}
                },
                "required": ["project", "module", "summary", "evidence"],
                "additionalProperties": false
            }),
            Self::Review => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string"},
                    "memory_id": {"type": "integer", "minimum": 1}
                },
                "required": ["employee_id", "memory_id"],
                "additionalProperties": false
            }),
            Self::Supersede => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string"},
                    "old_memory_id": {"type": "integer", "minimum": 1},
                    "new_memory_id": {"type": "integer", "minimum": 1}
                },
                "required": ["employee_id", "old_memory_id", "new_memory_id"],
                "additionalProperties": false
            }),
            Self::Disable => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["disable", "enable"]},
                    "employee_id": {"type": "string"},
                    "memory_id": {"type": "integer", "minimum": 1}
                },
                "required": ["action", "employee_id", "memory_id"],
                "additionalProperties": false
            }),
            Self::Forget => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string"},
                    "memory_id": {"type": "integer", "minimum": 1}
                },
                "required": ["employee_id", "memory_id"],
                "additionalProperties": false
            }),
            Self::Archive => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["archive", "restore", "purge"]},
                    "project": {"type": "string"}
                },
                "required": ["action", "project"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct MemoryTool {
    op: MemoryOp,
}

impl MemoryTool {
    pub fn all() -> Vec<Self> {
        MemoryOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: MemoryOp) -> Self {
        Self { op }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum MemoryArgs {
    Query(MemoryQueryArgs),
    Propose(MemoryProposeArgs),
    Review(MemoryReviewArgs),
    Supersede(MemorySupersedeArgs),
    Disable(MemoryDisableArgs),
    Forget(MemoryForgetArgs),
    Archive(MemoryArchiveArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryQueryArgs {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub employee_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryProposeArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub employee_id: Option<String>,
    pub project: String,
    pub module: String,
    #[schemars(description = "Concise verified conclusion to remember.")]
    pub summary: String,
    #[schemars(description = "Supporting evidence or source reference.")]
    pub evidence: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryReviewArgs {
    pub employee_id: String,
    pub memory_id: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemorySupersedeArgs {
    pub employee_id: String,
    pub old_memory_id: i64,
    pub new_memory_id: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryDisableArgs {
    pub action: String,
    pub employee_id: String,
    pub memory_id: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryForgetArgs {
    pub employee_id: String,
    pub memory_id: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryArchiveArgs {
    pub action: String,
    pub project: String,
}

impl Tool<CompanyPermissionContext> for MemoryTool {
    type Args = MemoryArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        match self.op {
            MemoryOp::Query => schema_for_type::<MemoryQueryArgs>(),
            MemoryOp::Propose => schema_for_type::<MemoryProposeArgs>(),
            MemoryOp::Review => schema_for_type::<MemoryReviewArgs>(),
            MemoryOp::Supersede => schema_for_type::<MemorySupersedeArgs>(),
            MemoryOp::Disable => schema_for_type::<MemoryDisableArgs>(),
            MemoryOp::Forget => schema_for_type::<MemoryForgetArgs>(),
            MemoryOp::Archive => schema_for_type::<MemoryArchiveArgs>(),
        }
    }

    fn risk(&self) -> ToolRisk {
        self.op.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<MemoryArgs> {
        match self.op {
            MemoryOp::Query => serde_json::from_value::<MemoryQueryArgs>(arguments)
                .map(MemoryArgs::Query)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemoryOp::Propose => serde_json::from_value::<MemoryProposeArgs>(arguments)
                .map(MemoryArgs::Propose)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemoryOp::Review => serde_json::from_value::<MemoryReviewArgs>(arguments)
                .map(MemoryArgs::Review)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemoryOp::Supersede => serde_json::from_value::<MemorySupersedeArgs>(arguments)
                .map(MemoryArgs::Supersede)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemoryOp::Disable => serde_json::from_value::<MemoryDisableArgs>(arguments)
                .map(MemoryArgs::Disable)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemoryOp::Forget => serde_json::from_value::<MemoryForgetArgs>(arguments)
                .map(MemoryArgs::Forget)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MemoryOp::Archive => serde_json::from_value::<MemoryArchiveArgs>(arguments)
                .map(MemoryArgs::Archive)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: MemoryArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match (self.op, args) {
            (MemoryOp::Query, MemoryArgs::Query(args)) => ops::query(ctx, &args)?,
            (MemoryOp::Propose, MemoryArgs::Propose(args)) => ops::propose(ctx, &args)?,
            (MemoryOp::Review, MemoryArgs::Review(args)) => ops::review(ctx, &args)?,
            (MemoryOp::Supersede, MemoryArgs::Supersede(args)) => ops::supersede(ctx, &args)?,
            (MemoryOp::Disable, MemoryArgs::Disable(args)) => ops::disable(ctx, &args)?,
            (MemoryOp::Forget, MemoryArgs::Forget(args)) => ops::forget(ctx, &args)?,
            (MemoryOp::Archive, MemoryArgs::Archive(args)) => ops::archive(ctx, &args)?,
            _ => {
                return Err(AgentError::InvalidArguments(
                    "arguments must match memory operation".into(),
                ));
            }
        };
        Ok(ToolOutput::json(value))
    }
}

#[cfg(test)]
#[path = "memory_tool_tests.rs"]
mod tests;
