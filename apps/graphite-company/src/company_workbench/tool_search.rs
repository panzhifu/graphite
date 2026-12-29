//! Deferred company tool catalog and search/load meta-tool contract.

use pg_agent_core::{ToolRisk, ToolSpec};
use serde_json::json;

pub const TOOL_SEARCH_NAME: &str = "company.tool.search";

const DEFERRED_TOOL_NAMES: &[&str] = &[
    "company.department.query",
    "company.github.query",
    "company.github.write",
    "company.memory.propose",
    "company.memory.query",
    "company.plugin.install",
    "company.project.archive",
    "company.project.clone",
    "company.project.delete",
    "company.project.register",
    "company.project.update",
    "company.task.match",
];

pub fn is_deferred_tool(name: &str) -> bool {
    DEFERRED_TOOL_NAMES.contains(&name)
}

pub fn tool_search_spec() -> ToolSpec {
    ToolSpec {
        name: TOOL_SEARCH_NAME.into(),
        description: "Search or load deferred company tools. Use action=search with keywords to find tool names and summaries; use action=load with exact names to make those tools callable on the next step.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["search", "load"]},
                "query": {"type": "string", "description": "Keywords or tool name for action=search."},
                "tools": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Exact tool names for action=load."
                }
            },
            "required": ["action"],
            "additionalProperties": false
        }),
        risk: ToolRisk::ReadOnly,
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
