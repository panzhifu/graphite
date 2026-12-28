use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use pg_model::AssetRef;

/// Current schema version of an [`EmployeeNode`] payload.
pub const EMPLOYEE_NODE_VERSION: u32 = 2;

/// Current schema version of an [`EmployeeRef`] payload.
pub const EMPLOYEE_REF_VERSION: u32 = 1;

/// Current schema version of a [`CompanyMeta`] payload.
pub const COMPANY_META_VERSION: u32 = 1;

/// Stable employee identifier: `GH-` followed by four ASCII digits.
///
/// Construction validates the format, so invalid IDs never enter a payload.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EmployeeId(String);

/// Returned when a string is not `GH-` followed by four ASCII digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidEmployeeId;

impl fmt::Display for InvalidEmployeeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("employee id must be GH- followed by four ASCII digits")
    }
}

impl std::error::Error for InvalidEmployeeId {}

impl EmployeeId {
    /// Parse and validate an employee identifier.
    pub fn parse(input: &str) -> Result<Self, InvalidEmployeeId> {
        let bytes = input.as_bytes();
        if bytes.len() == 7
            && bytes.starts_with(b"GH-")
            && bytes[3..].iter().all(|byte| byte.is_ascii_digit())
        {
            Ok(Self(input.to_owned()))
        } else {
            Err(InvalidEmployeeId)
        }
    }

    /// The normalized identifier text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for EmployeeId {
    type Err = InvalidEmployeeId;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input)
    }
}

impl fmt::Display for EmployeeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<EmployeeId> for String {
    fn from(id: EmployeeId) -> Self {
        id.0
    }
}

impl Serialize for EmployeeId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for EmployeeId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw)
            .map_err(|_| de::Error::custom("employee id must be GH- followed by four ASCII digits"))
    }
}

/// Employment status stored in the `employees.status` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmploymentStatus {
    Trial,
    Active,
    Departed,
    Unassigned,
}

/// Status of one historical appointment row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppointmentStatus {
    Trial,
    Active,
    Departed,
}

/// Purpose of an employee-to-tag association.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmployeeTagKind {
    Identity,
    Direction,
    Verified,
    Topic,
}

/// Status of a work memory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStatus {
    Pending,
    Verified,
    Superseded,
    Disabled,
}

/// Kind of reference target carrying shared tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagTargetType {
    Project,
    Document,
}

/// Department identity and display name embedded in an employee profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepartmentRef {
    pub id: i64,
    pub name: String,
}

/// One row of the `appointments` table, keeping the original appointment
/// dates, reporting object, review agreement and duty limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmployeeAppointment {
    /// Role id referenced by `appointments.role`.
    pub role: String,
    pub reports_to: String,
    pub status: AppointmentStatus,
    /// ISO-8601 calendar date (`YYYY-MM-DD`).
    pub start_date: String,
    /// Present exactly when `status` is `departed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<String>,
}

/// Complete employee profile derived from the `employees`, `employee_roles`,
/// `employee_skills` and `appointments` tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmployeeProfile {
    pub name: String,
    /// Human-facing employee number. It is separate from `employee_id` and may
    /// be recycled from a departed employee; older nodes leave it empty and are
    /// read as their `employee_id`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_number: String,
    /// Free-form kind text from `employees.kind` (for example `AI`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub status: EmploymentStatus,
    /// Direction text; may be empty for a newly registered trial employee.
    pub direction: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager_id: Option<EmployeeId>,
    /// Formal department, taken from `employees.department_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department: Option<DepartmentRef>,
    /// Role ids from `employee_roles`, ordered by `position`.
    pub role_ids: Vec<String>,
    /// Skill ids from `employee_skills`, ordered by `position`. Display labels
    /// live in [`CompanyMeta::skill_labels`].
    pub skills: Vec<String>,
    /// Employee start date from `employees.start_date` (`YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    pub appointments: Vec<EmployeeAppointment>,
}

/// Employee tag association joined with the shared tag dictionary entry so a
/// profile node shows its labels without a lookup. The dictionary itself stays
/// in [`CompanyMeta::tag_dictionary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmployeeTag {
    pub tag_id: i64,
    pub name: String,
    pub description: String,
    pub kind: EmployeeTagKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

/// One row of the `memories` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmployeeMemory {
    pub id: i64,
    pub project: String,
    pub module: String,
    pub summary: String,
    pub evidence: String,
    pub status: MemoryStatus,
    /// Unix timestamp seconds (`memories.created_at`).
    pub created_at: i64,
    /// Present exactly when `status` is `superseded`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_at: Option<i64>,
    /// Replacement memory id in the same employee's list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<i64>,
}

/// One row of the `reviews` table plus the fields parsed from
/// `original_json`. The raw JSON text is kept verbatim as the source of truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmployeeReview {
    /// Original review source file name
    /// (`<employee_id>-<task sha256>.json`).
    pub source_file: String,
    /// Original review JSON text.
    pub original_json: String,
    pub kind: String,
    /// Role id the review was written against.
    pub role: String,
    pub start_date: String,
    pub date: String,
    pub task: String,
    pub reviewer: String,
    pub evidence: String,
    pub sha256: String,
    /// Short review summary (the `comment` field of the original JSON).
    pub comment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
}

/// Complete employee profile payload for nodes on the
/// company overview canvas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmployeeNode {
    pub schema_version: u32,
    pub employee_id: EmployeeId,
    pub profile: EmployeeProfile,
    pub memories: Vec<EmployeeMemory>,
    pub reviews: Vec<EmployeeReview>,
    /// Fixed avatar GLB asset, when the employee has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<AssetRef>,
}

/// Lightweight reference payload for nodes on canvases
/// other than the company overview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmployeeRef {
    pub schema_version: u32,
    pub employee_id: EmployeeId,
}

/// One row of the `departments` compatibility DTO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompanyDepartment {
    pub id: i64,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<i64>,
}

/// Current schema version of a [`DepartmentNode`] payload.
pub const DEPARTMENT_NODE_VERSION: u32 = 1;

/// Department payload carried by a group node on the company canvas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepartmentNode {
    pub schema_version: u32,
    pub id: i64,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_employee_id: Option<EmployeeId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<CompanyRole>,
}

impl DepartmentNode {
    pub fn new(id: i64, name: impl Into<String>, parent_id: Option<i64>) -> Self {
        Self {
            schema_version: DEPARTMENT_NODE_VERSION,
            id,
            name: name.into(),
            parent_id,
            supervisor_employee_id: None,
            roles: Vec::new(),
        }
    }

    pub fn as_department(&self) -> CompanyDepartment {
        CompanyDepartment {
            id: self.id,
            name: self.name.clone(),
            parent_id: self.parent_id,
        }
    }
}

/// One row of the `roles` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompanyRole {
    pub id: String,
    pub title: String,
    pub department_id: i64,
}

/// One row of the shared `tags` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagDefinition {
    pub id: i64,
    pub name: String,
    /// Normalized lookup key (NFC, case-folded, whitespace-collapsed).
    pub name_key: String,
    pub description: String,
}

/// One registered project or document reference from `tag_targets`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyTagTarget {
    pub target_type: TagTargetType,
    pub target_id: String,
    pub title: String,
}

/// One association between a registered target and a shared tag, from
/// `target_tags`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetTagLink {
    pub target_type: TagTargetType,
    pub target_id: String,
    pub tag_id: i64,
}

/// One archived project marker from `archived_projects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedProject {
    pub project: String,
    /// Unix timestamp seconds when the project was archived.
    pub archived_at: i64,
}

/// Organization metadata payload for nodes on the
/// company overview canvas.
///
/// `pilot_meta` columns (`home_key`, `imported_at`, database
/// `schema_version`) are local database identity and are intentionally not part
/// of this canvas contract; `schema_version` here is the payload version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompanyMeta {
    pub schema_version: u32,
    pub root: String,
    /// Legacy embedded departments, retained only for decoding old overview
    /// payloads; directory edits migrate them into department nodes.
    #[serde(default)]
    pub departments: Vec<CompanyDepartment>,
    /// Legacy embedded roles, retained only for decoding old overview payloads.
    #[serde(default)]
    pub roles: Vec<CompanyRole>,
    /// `skills.id` to `skills.label`; `None` means the label is NULL and the
    /// id is used for display.
    pub skill_labels: BTreeMap<String, Option<String>>,
    pub tag_dictionary: Vec<TagDefinition>,
    pub legacy_tag_targets: Vec<LegacyTagTarget>,
    pub target_tags: Vec<TargetTagLink>,
    pub archived_projects: Vec<ArchivedProject>,
}

#[cfg(test)]
mod tests;
