//! Pure argument construction and command preview for the agent panel.
//!
//! Everything here is text-only: the preview is designed for the existing
//! offline input parser, and never submits a tool call or bypasses approval.

use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ConnectNodesInput {
    pub(super) source: String,
    pub(super) target: String,
    pub(super) kind: String,
    pub(super) source_port: String,
    pub(super) target_port: String,
    pub(super) use_ports: bool,
}

/// Build canonical JSON arguments for `canvas.connect_nodes`.
///
/// Empty kind is omitted so the core keeps its default edge kind. Ordinary
/// mode never emits port fields; port mode emits both and fills empty sides
/// with `out` / `in`.
pub(super) fn connect_nodes_arguments(input: &ConnectNodesInput) -> Value {
    let mut arguments = json!({
        "source": input.source.trim(),
        "target": input.target.trim(),
    });
    let kind = input.kind.trim();
    if !kind.is_empty() {
        arguments["kind"] = Value::String(kind.into());
    }
    if input.use_ports {
        let source_port = input.source_port.trim();
        let target_port = input.target_port.trim();
        arguments["source_port"] = Value::String(if source_port.is_empty() {
            "out".into()
        } else {
            source_port.into()
        });
        arguments["target_port"] = Value::String(if target_port.is_empty() {
            "in".into()
        } else {
            target_port.into()
        });
    }
    arguments
}

/// Render a compact command that `runtime::response` already parses into a
/// tool name plus JSON arguments. No execution happens here.
pub(super) fn command_preview(name: &str, arguments: &Value) -> String {
    let json = serde_json::to_string(arguments)
        .expect("tool argument values produced by the panel are serializable");
    format!("{name} {json}")
}

#[cfg(test)]
#[path = "tool_form_args_tests.rs"]
mod tests;
