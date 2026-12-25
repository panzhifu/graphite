//! Tool dispatch boundary consumed by the Agent loop.
//!
//! The loop only needs descriptors, risk metadata and an execution result. The
//! host owns the concrete tool trait, registry, canvas port and parameter
//! conversion.

use pg_tool_api::ToolRisk;
pub use pg_tool_api::ToolSpec;
use serde_json::Value;

use crate::error::AgentResult;

pub trait ToolDispatcher: Send + Sync {
    fn specs(&self) -> Vec<ToolSpec>;

    fn risk(&self, name: &str) -> Option<ToolRisk>;

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String>;
}
