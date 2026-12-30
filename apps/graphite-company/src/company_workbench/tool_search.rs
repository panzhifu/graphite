//! `tool_search` meta-tool contract and preview helper.

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_tool_runtime::schema_for_type;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::tool_meta::tool_search_meta;

pub const TOOL_SEARCH_NAME: &str = "tool_search";

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolSearchArgs {
    #[schemars(
        description = "Keywords, task description, server name, exact tool name (company.member.update) or MCP wire name (mcp__github__create_issue)."
    )]
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 20))]
    #[schemars(description = "Maximum tools to load; defaults to 8.")]
    pub limit: Option<u32>,
}

impl ToolSearchArgs {
    pub fn parse(arguments: &Value) -> AgentResult<Self> {
        let args: Self = serde_json::from_value(arguments.clone())
            .map_err(|error| AgentError::InvalidArguments(format!("invalid arguments: {error}")))?;
        if args.query.trim().is_empty() {
            return Err(AgentError::InvalidArguments(
                "query must be a non-empty string".into(),
            ));
        }
        if let Some(limit) = args.limit
            && !(1..=pg_tool_search::max_limit() as u32).contains(&limit)
        {
            return Err(AgentError::InvalidArguments(format!(
                "limit must be between 1 and {}",
                pg_tool_search::max_limit()
            )));
        }
        Ok(args)
    }

    pub fn limit_usize(&self) -> usize {
        self.limit
            .map(|value| value as usize)
            .unwrap_or_else(pg_tool_search::default_limit)
    }
}

pub fn is_subagent_tool(name: &str) -> bool {
    matches!(
        name,
        "spawn_agent" | "list_agents" | "send_message" | "wait_agent" | "interrupt_agent"
    )
}

pub fn tool_search_spec() -> ToolSpec {
    ToolSpec {
        name: TOOL_SEARCH_NAME.into(),
        description: "Search deferred tools (company, plugin and MCP) by name, description, category, keywords, guidance or parameter fields. Matching tools are loaded automatically and callable on the next step. Use a short natural-language query, an exact tool name such as company.member.update or mcp.github.create_issue, a wire name such as mcp__github__create_issue, or select:company.task.match,company.project.update to load exact tools in one call. limit defaults to 8 (1-20); select: returns all explicitly requested matches.".into(),
        parameters: schema_for_type::<ToolSearchArgs>(),
        risk: ToolRisk::ReadOnly,
        meta: tool_search_meta(),
        ..Default::default()
    }
}

pub fn description_preview(description: &str) -> String {
    const MAX_CHARS: usize = 160;
    let collapsed = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut preview: String = collapsed.chars().take(MAX_CHARS).collect();
    if collapsed.chars().count() > MAX_CHARS {
        preview.push('…');
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preview_collapses_whitespace_and_truncates() {
        assert_eq!(
            description_preview("  first line\n\nsecond   line  "),
            "first line second line"
        );
        let long = "字".repeat(161);
        let preview = description_preview(&long);
        assert_eq!(preview.chars().count(), 161);
        assert!(preview.ends_with('…'));
    }

    #[test]
    fn parse_rejects_empty_query_and_out_of_range_limit() {
        assert!(ToolSearchArgs::parse(&json!({"query": "  "})).is_err());
        assert!(ToolSearchArgs::parse(&json!({"query": "github", "limit": 0})).is_err());
        assert!(ToolSearchArgs::parse(&json!({"query": "github", "limit": 21})).is_err());
        let args = ToolSearchArgs::parse(&json!({"query": "github", "limit": 20})).unwrap();
        assert_eq!(args.limit_usize(), 20);
    }
}
