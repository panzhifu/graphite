//! Read-only company asset inventory tool.

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::asset_library;
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

pub const NAME: &str = "company.asset.query";

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetQueryArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

pub struct AssetQueryTool;

impl Tool<CompanyPermissionContext> for AssetQueryTool {
    type Args = AssetQueryArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Query the unified company asset inventory: software project repositories (PRJ-xxxx with path, branch, priority and status), installed skills (with source, checksum and resource count) and content-addressed canvas resource assets (hash, MIME, size, owner and resource path). Optional kind filters to software, skill or resource; optional query filters by text.".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::ASSET_READ).ok()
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
        args: AssetQueryArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let kind = args
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let query = args
            .query
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let overview = asset_library::query_assets(&ctx.workspace.config_root, kind, query)
            .map_err(|error| AgentError::ToolFailed {
                name: NAME.into(),
                message: error,
            })?;
        let overview = serde_json::to_value(&overview).map_err(|error| AgentError::ToolFailed {
            name: NAME.into(),
            message: format!("serialize result: {error}"),
        })?;
        Ok(ToolOutput::json(overview))
    }
}
