use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    error::{AgentError, AgentResult},
    permission::ToolRisk,
    session::ToolCallId,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default)]
    pub risk: ToolRisk,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub call_id: ToolCallId,
    pub name: String,
    pub output: String,
    pub ok: bool,
}

pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;

    fn execute(&self, arguments: &Value) -> AgentResult<String>;
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<String, Box<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<T: Tool + 'static>(&mut self, tool: T) {
        let spec = tool.spec();
        self.tools.insert(spec.name.clone(), Box::new(tool));
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools.values().map(|tool| tool.spec()).collect()
    }

    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.tools.get(name).map(|tool| tool.spec().risk)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.get(name).map(|tool| tool.as_ref())
    }

    pub fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| AgentError::UnknownTool(name.to_string()))?;
        tool.execute(arguments)
            .map_err(|error| AgentError::ToolFailed {
                name: name.to_string(),
                message: error.to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct EchoTool;

    impl Tool for EchoTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "echo".into(),
                description: "Echo text".into(),
                parameters: json!({"type": "object"}),
                risk: ToolRisk::ReadOnly,
            }
        }

        fn execute(&self, arguments: &Value) -> AgentResult<String> {
            Ok(arguments
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string())
        }
    }

    #[test]
    fn registry_executes_tool() {
        let mut registry = ToolRegistry::new();
        registry.register(EchoTool);

        let output = registry.execute("echo", &json!({"text": "hello"})).unwrap();

        assert_eq!(output, "hello");
        assert!(registry.contains("echo"));
    }

    #[test]
    fn registry_reports_unknown_tool() {
        let registry = ToolRegistry::new();

        assert!(matches!(
            registry.execute("missing", &json!({})),
            Err(AgentError::UnknownTool(name)) if name == "missing"
        ));
    }
}
