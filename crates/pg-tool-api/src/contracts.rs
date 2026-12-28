//! Pure tool contracts shared by the runtime and host adapters.
//!
//! These types contain no IO, no registry state and no UI dependency.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Stable capability identifier in `module.action` form.
///
/// Capabilities are declared by tools and checked by the host permission
/// layer. They are deliberately distinct from tool names so multiple tool
/// entry points can share one capability.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolCapability(String);

/// Returned when a capability is empty, too long or contains invalid characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidToolCapability;

impl fmt::Display for InvalidToolCapability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("capability must be 1-128 characters of [a-z0-9_.-] and start with a letter")
    }
}

impl std::error::Error for InvalidToolCapability {}

impl ToolCapability {
    pub fn parse(value: &str) -> Result<Self, InvalidToolCapability> {
        let valid = !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_lowercase())
            && value.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'_' | b'.' | b'-')
            })
            && !value.contains("..");
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(InvalidToolCapability)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ToolCapability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ToolCapability {
    type Err = InvalidToolCapability;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input)
    }
}

/// One model-facing content block returned by a tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum ToolContent {
    Text { text: String },
}

impl ToolContent {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }
}

/// Pure output declaration of a tool.
///
/// `schema` validates the canonical JSON value returned by the tool body.
/// `render` is supplied by the runtime tool definition because it is a
/// callback; this type only carries the serializable part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolOutputSpec {
    pub schema: Value,
}

impl Default for ToolOutputSpec {
    fn default() -> Self {
        Self {
            schema: serde_json::json!({"type": "string"}),
        }
    }
}

/// Structured failure detail kept beside the model-facing error text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolErrorInfo {
    pub name: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ToolErrorInfo {
    pub fn new(name: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            code: code.into(),
            reason: None,
        }
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }
}

/// Normalized tool failure passed through the execution pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolFailure {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<ToolErrorInfo>,
}

impl ToolFailure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            info: None,
        }
    }

    pub fn with_info(mut self, info: ToolErrorInfo) -> Self {
        self.info = Some(info);
        self
    }
}

impl fmt::Display for ToolFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ToolFailure {}

/// Policy decision before a tool body runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolDecision {
    #[default]
    Allow,
    Deny,
    Ask,
}

/// Monotonic guard denial after the reorderable pre-execute decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolGuardDenial {
    pub reason: String,
    pub info: Option<ToolErrorInfo>,
}

impl ToolGuardDenial {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            info: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_accepts_module_action_ids() {
        for good in [
            "canvas.create_node",
            "company.task.read",
            "developer.shell",
            "workflow.start",
        ] {
            let capability = ToolCapability::parse(good).unwrap();
            assert_eq!(capability.as_str(), good);
            assert_eq!(capability.to_string(), good);
        }
    }

    #[test]
    fn capability_rejects_invalid_ids() {
        for bad in [
            "",
            "Canvas.Read",
            "canvas..read",
            "1canvas.read",
            "canvas read",
            "a/b",
        ] {
            assert!(ToolCapability::parse(bad).is_err(), "should reject {bad}");
        }
        assert!(ToolCapability::parse(&"a".repeat(129)).is_err());
    }

    #[test]
    fn capability_round_trips_json_as_transparent_string() {
        let value = serde_json::to_value(ToolCapability::parse("company.document.update").unwrap())
            .unwrap();
        assert_eq!(value, serde_json::json!("company.document.update"));
        let back: ToolCapability = serde_json::from_value(value).unwrap();
        assert_eq!(back.as_str(), "company.document.update");
    }

    #[test]
    fn failure_and_content_serialize_stably() {
        let failure = ToolFailure::new("denied").with_info(
            ToolErrorInfo::new("company.task", "PERMISSION_DENIED")
                .with_reason("missing company.task.assign"),
        );
        let value = serde_json::to_value(&failure).unwrap();
        assert_eq!(value["info"]["code"], "PERMISSION_DENIED");
        assert_eq!(value["info"]["reason"], "missing company.task.assign");
        let content = serde_json::to_value(ToolContent::text("ok")).unwrap();
        assert_eq!(content, serde_json::json!({"type": "text", "text": "ok"}));
    }
}
