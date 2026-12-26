use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Current schema version of a [`TaskNode`] payload.
pub const TASK_NODE_VERSION: u32 = 1;

/// Lifecycle status of a task. Mirrors the small state machine used by the
/// company workbench, but the value is stored directly on the node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskNodeStatus {
    /// Drafted but not yet queued.
    Proposed,
    /// Queued and ready to be picked up.
    Ready,
    /// Currently being worked on.
    InProgress,
    /// Waiting for a document/result review.
    AwaitingReview,
    /// Finished successfully.
    Completed,
    /// Temporarily blocked.
    Blocked,
    /// Abandoned.
    Cancelled,
}

impl TaskNodeStatus {
    /// Whether this status is terminal (no further transitions expected).
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }

    /// Stable display label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Proposed => "待定",
            Self::Ready => "待开始",
            Self::InProgress => "进行中",
            Self::AwaitingReview => "待评审",
            Self::Completed => "已完成",
            Self::Blocked => "受阻",
            Self::Cancelled => "已取消",
        }
    }
}

/// An assignee identifier (`GH-` followed by four ASCII digits).
///
/// Validated on construction so an invalid id never enters a payload. Kept
/// independent from [`crate::employee_node::EmployeeId`] so the task contract
/// does not depend on the employee module; the format is identical.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AssigneeId(String);

/// Returned when a string is not `GH-` followed by four ASCII digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidAssigneeId;

impl fmt::Display for InvalidAssigneeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("assignee id must be GH- followed by four ASCII digits")
    }
}

impl std::error::Error for InvalidAssigneeId {}

impl AssigneeId {
    /// Parse and validate an assignee identifier.
    pub fn parse(input: &str) -> Result<Self, InvalidAssigneeId> {
        let bytes = input.as_bytes();
        if bytes.len() == 7
            && bytes.starts_with(b"GH-")
            && bytes[3..].iter().all(|byte| byte.is_ascii_digit())
        {
            Ok(Self(input.to_owned()))
        } else {
            Err(InvalidAssigneeId)
        }
    }

    /// The normalized identifier text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for AssigneeId {
    type Err = InvalidAssigneeId;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input)
    }
}

impl fmt::Display for AssigneeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for AssigneeId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for AssigneeId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Complete task payload for nodes.
///
/// The node *is* the task. All fields are lightweight and self-contained; the
/// payload never references an external task record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskNode {
    pub schema_version: u32,
    pub title: String,
    pub status: TaskNodeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<AssigneeId>,
    /// Free-form task description / acceptance notes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl TaskNode {
    /// Build a fresh task node with the given title in [`TaskNodeStatus::Proposed`].
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            schema_version: TASK_NODE_VERSION,
            title: title.into(),
            status: TaskNodeStatus::Proposed,
            assignee: None,
            description: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    fn sample() -> TaskNode {
        TaskNode {
            schema_version: TASK_NODE_VERSION,
            title: "生成 3D 形象".into(),
            status: TaskNodeStatus::InProgress,
            assignee: Some(AssigneeId::parse("GH-0004").unwrap()),
            description: "为缺失形象的员工生成模型".into(),
        }
    }

    #[test]
    fn round_trips_through_attribute_json() {
        let node = sample();
        let json = serde_json::to_string(&node).unwrap();
        let back: TaskNode = serde_json::from_str(&json).unwrap();
        assert_eq!(node, back);
    }

    #[test]
    fn optional_fields_may_be_omitted() {
        let node = TaskNode::new("待定任务");
        let json = serde_json::to_string(&node).unwrap();
        assert!(!json.contains("assignee"));
        assert!(!json.contains("description"));
        let back: TaskNode = serde_json::from_str(&json).unwrap();
        assert_eq!(back, node);
    }

    #[test]
    fn assignee_accepts_only_gh_plus_four_digits() {
        assert!(AssigneeId::parse("GH-0001").is_ok());
        for bad in ["GH-001", "GH-00001", "gh-0001", "XX-0001", "GH-00a1", ""] {
            assert!(AssigneeId::parse(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn status_serializes_as_snake_case() {
        let json = serde_json::to_string(&TaskNode::new("t")).unwrap();
        assert!(json.contains("\"proposed\""));
        let mut node = TaskNode::new("t");
        node.status = TaskNodeStatus::AwaitingReview;
        let json = serde_json::to_string(&node).unwrap();
        assert!(json.contains("\"awaiting_review\""));
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let raw = r#"{"schema_version":1,"title":"t","status":"ready","extra":1}"#;
        let err = serde_json::from_str::<TaskNode>(raw);
        assert!(err.is_err());
    }

    #[test]
    fn missing_required_fields_are_rejected() {
        let raw = r#"{"schema_version":1,"status":"ready"}"#;
        let err = serde_json::from_str::<TaskNode>(raw);
        assert!(err.is_err());
    }
}
