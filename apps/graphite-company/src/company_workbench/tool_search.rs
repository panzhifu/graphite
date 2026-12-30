//! `tool_search` meta-tool contract and preview helper.

use pg_agent_core::{ToolRisk, ToolSpec};
use serde_json::json;

use super::tool_meta::tool_search_meta;

pub const TOOL_SEARCH_NAME: &str = "tool_search";

pub fn is_subagent_tool(name: &str) -> bool {
    matches!(
        name,
        "spawn_agent" | "list_agents" | "send_message" | "wait_agent" | "interrupt_agent"
    )
}

pub fn tool_search_spec() -> ToolSpec {
    ToolSpec {
        name: TOOL_SEARCH_NAME.into(),
        description: "Search deferred tools by name, description, category, keywords or parameter fields. Matching tools are loaded automatically and callable on the next step. Use a short natural-language query or exact tool name; limit defaults to 8 (max 20).".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Keywords, task description or exact tool name."},
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 20,
                    "description": "Maximum tools to load; defaults to 8."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        }),
        risk: ToolRisk::ReadOnly,
        meta: tool_search_meta(),
        ..Default::default()
    }
}

pub fn description_preview(description: &str) -> String {
    const MAX_CHARS: usize = 160;
    let mut preview: String = description.chars().take(MAX_CHARS).collect();
    if description.chars().count() > MAX_CHARS {
        preview.push('…');
    }
    preview
}
