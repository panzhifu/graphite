//! Project node payload stored on the company overview canvas.
//!
//! A project node binds a stable `PRJ-xxxx` id to a real local directory (Git
//! repository, Graphite project folder or plain folder) so employees, tasks
//! and Agent tools can resolve the project without hard-coded paths.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const PROJECT_NODE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProjectId(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidProjectId;

impl fmt::Display for InvalidProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("project id must be PRJ- followed by four ASCII digits")
    }
}

impl std::error::Error for InvalidProjectId {}

impl ProjectId {
    pub fn parse(input: &str) -> Result<Self, InvalidProjectId> {
        let bytes = input.as_bytes();
        if bytes.len() == 8
            && bytes.starts_with(b"PRJ-")
            && bytes[4..].iter().all(|byte| byte.is_ascii_digit())
        {
            Ok(Self(input.to_owned()))
        } else {
            Err(InvalidProjectId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ProjectId {
    type Err = InvalidProjectId;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input)
    }
}

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<ProjectId> for String {
    fn from(id: ProjectId) -> Self {
        id.0
    }
}

impl Serialize for ProjectId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ProjectId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(|_| {
            serde::de::Error::custom("project id must be PRJ- followed by four ASCII digits")
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKind {
    GitRepo,
    GraphiteProject,
    Folder,
}

impl ProjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitRepo => "git_repo",
            Self::GraphiteProject => "graphite_project",
            Self::Folder => "folder",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "git_repo" => Some(Self::GitRepo),
            "graphite_project" => Some(Self::GraphiteProject),
            "folder" => Some(Self::Folder),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GitRepo => "Git 仓库",
            Self::GraphiteProject => "Graphite 项目",
            Self::Folder => "目录",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    Active,
    Archived,
}

impl ProjectStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "进行中",
            Self::Archived => "已归档",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectNode {
    pub schema_version: u32,
    pub project_id: ProjectId,
    pub name: String,
    pub kind: ProjectKind,
    /// Absolute path to the real project directory.
    pub root_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_branch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub status: ProjectStatus,
    pub created_at: i64,
}

impl ProjectNode {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project_id: ProjectId,
        name: impl Into<String>,
        kind: ProjectKind,
        root_path: impl Into<String>,
        default_branch: impl Into<String>,
        description: impl Into<String>,
        created_at: i64,
    ) -> Self {
        Self {
            schema_version: PROJECT_NODE_VERSION,
            project_id,
            name: name.into(),
            kind,
            root_path: root_path.into(),
            default_branch: default_branch.into(),
            description: description.into(),
            status: ProjectStatus::Active,
            created_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_id_accepts_only_prj_plus_four_digits() {
        for valid in ["PRJ-0000", "PRJ-0001", "PRJ-9999"] {
            assert_eq!(valid.parse::<ProjectId>().unwrap().as_str(), valid);
        }
        for invalid in ["PRJ-1", "PJ-0001", "PRJ-00001", "prj-0001", "PRJ-ABCD"] {
            assert!(invalid.parse::<ProjectId>().is_err(), "{invalid}");
        }
    }

    #[test]
    fn project_node_round_trips_and_omits_empty_optional_fields() {
        let node = ProjectNode::new(
            "PRJ-0001".parse().unwrap(),
            "Graphite",
            ProjectKind::GitRepo,
            "/tmp/graphite",
            "main",
            "",
            100,
        );
        let json = serde_json::to_string(&node).unwrap();
        assert!(!json.contains("description"));
        let back: ProjectNode = serde_json::from_str(&json).unwrap();
        assert_eq!(back, node);
        assert_eq!(ProjectStatus::Archived.as_str(), "archived");
        assert_eq!(ProjectKind::GraphiteProject.label(), "Graphite 项目");
    }
}
