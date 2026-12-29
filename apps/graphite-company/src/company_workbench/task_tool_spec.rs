//! Tool names, descriptions and argument schemas for company task tools.

use pg_agent_core::ToolRisk;
use serde_json::{Value, json};

use crate::company_workbench::permissions::capabilities;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskOp {
    Query,
    Create,
    Assign,
    Project,
    Department,
    Priority,
    Match,
    Update,
    Review,
    Cancel,
}

impl TaskOp {
    pub const ALL: [Self; 10] = [
        Self::Query,
        Self::Create,
        Self::Assign,
        Self::Project,
        Self::Department,
        Self::Priority,
        Self::Match,
        Self::Update,
        Self::Review,
        Self::Cancel,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.task.query",
            Self::Create => "company.task.create",
            Self::Assign => "company.task.assign",
            Self::Project => "company.task.set_project",
            Self::Department => "company.task.set_department",
            Self::Priority => "company.task.set_priority",
            Self::Match => "company.task.match",
            Self::Update => "company.task.update",
            Self::Review => "company.task.review",
            Self::Cancel => "company.task.cancel",
        }
    }

    pub(super) fn capability(self) -> &'static str {
        match self {
            Self::Query | Self::Match => capabilities::TASK_READ,
            Self::Create => capabilities::TASK_CREATE,
            Self::Assign | Self::Project | Self::Department | Self::Priority => {
                capabilities::TASK_ASSIGN
            }
            Self::Update => capabilities::TASK_UPDATE_OWN,
            Self::Review => capabilities::TASK_REVIEW,
            Self::Cancel => capabilities::TASK_CANCEL,
        }
    }

    pub(super) fn risk(self) -> ToolRisk {
        match self {
            Self::Query | Self::Match => ToolRisk::ReadOnly,
            _ => ToolRisk::Write,
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "List company tasks (optional status/priority/project/assignee/department filters) or get one task with baseline/candidate document pins, diffs and review history."
            }
            Self::Create => {
                "Create a company task. Optionally link company documents by document_id, assign an employee, link a project node, set priority (low/normal/high/urgent) and mark it Ready."
            }
            Self::Assign => {
                "Reassign a company task using its current revision. Pass assignee_id=null to unassign."
            }
            Self::Project => {
                "Set or clear a company task's project node using its current revision (only before the task starts). Pass project_id=null to unlink."
            }
            Self::Department => {
                "Set or clear a company task's department using its current revision (only before the task starts). Pass department_id=null to clear."
            }
            Self::Priority => {
                "Set a non-terminal company task's priority (low, normal, high or urgent) using its current revision."
            }
            Self::Match => {
                "Suggest active employees for a task by matching skills, direction, tags and department, with open task load as a tie-breaker."
            }
            Self::Update => {
                "Advance an owned task: start (pins documents), propose_completion (requires changed documents), block or resume."
            }
            Self::Review => {
                "Submit a review decision (accepted / rejected / changes_requested) for a task awaiting document review."
            }
            Self::Cancel => "Cancel a non-terminal company task with a reason.",
        }
    }

    pub(super) fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "get"]},
                    "task_id": {"type": "string", "description": "Task UUID for action=get."},
                    "status": {"type": "string", "description": "Optional status filter for action=list."},
                    "priority": {"type": "string", "enum": ["low", "normal", "high", "urgent"], "description": "Optional priority filter for action=list."},
                    "project_id": {"type": "string", "description": "Optional project node filter for action=list."},
                    "assignee_id": {"type": "string", "description": "Optional employee id filter for action=list."},
                    "department_id": {"type": "integer", "minimum": 1, "description": "Optional department id filter for action=list."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            Self::Create => json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "department_id": {"type": "integer", "minimum": 1},
                    "assignee_id": {"type": ["string", "null"], "description": "Employee id such as GH-0002."},
                    "documents": {
                        "type": "array",
                        "items": {"type": ["string", "object"]},
                        "description": "Company document ids, or {canvas_id, node_id} references."
                    },
                    "project_id": {"type": "string", "description": "Optional company project node PRJ-xxxx for project worktree check/merge tasks."},
                    "priority": {"type": "string", "enum": ["low", "normal", "high", "urgent"], "description": "Optional priority; defaults to normal."},
                    "ready": {"type": "boolean", "description": "Mark Ready immediately; requires at least one document or a project."}
                },
                "required": ["title"],
                "additionalProperties": false
            }),
            Self::Assign => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "assignee_id": {"type": ["string", "null"]}
                },
                "required": ["task_id", "expected_revision", "assignee_id"],
                "additionalProperties": false
            }),
            Self::Project => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "project_id": {"type": ["string", "null"], "description": "Active project node PRJ-xxxx or null to unlink."}
                },
                "required": ["task_id", "expected_revision", "project_id"],
                "additionalProperties": false
            }),
            Self::Department => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "department_id": {"type": ["integer", "null"], "description": "Department id or null to clear."}
                },
                "required": ["task_id", "expected_revision", "department_id"],
                "additionalProperties": false
            }),
            Self::Priority => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "priority": {"type": "string", "enum": ["low", "normal", "high", "urgent"]}
                },
                "required": ["task_id", "expected_revision", "priority"],
                "additionalProperties": false
            }),
            Self::Match => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string", "description": "Existing task whose title/department/project inform the match."},
                    "text": {"type": "string", "description": "Optional extra task requirement text."},
                    "department_id": {"type": "integer", "minimum": 1, "description": "Optional exact department filter."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 20}
                },
                "additionalProperties": false
            }),
            Self::Update => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "action": {"type": "string", "enum": ["start", "propose_completion", "block", "resume"]},
                    "reason": {"type": "string", "description": "Required for action=block."}
                },
                "required": ["task_id", "action"],
                "additionalProperties": false
            }),
            Self::Review => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "outcome": {"type": "string", "enum": ["accepted", "rejected", "changes_requested"]},
                    "comment": {"type": "string"}
                },
                "required": ["task_id", "outcome"],
                "additionalProperties": false
            }),
            Self::Cancel => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "reason": {"type": "string"}
                },
                "required": ["task_id", "reason"],
                "additionalProperties": false
            }),
        }
    }
}
