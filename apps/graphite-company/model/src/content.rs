use pg_model::{Document, KindId, Node, NodeContent, NodeFlags, NodeId, ResolvedCommand};
use serde::{Deserialize, Serialize};

use crate::{
    COMPANY_META_VERSION, CompanyMeta, DEPARTMENT_NODE_VERSION, DOCUMENT_NODE_VERSION,
    DepartmentNode, DocumentNode, EMPLOYEE_NODE_VERSION, EmployeeId, EmployeeNode,
    PROJECT_NODE_VERSION, ProjectNode, SKILL_DOCUMENT_VERSION, SkillDocument, valid_resource_path,
    valid_skill_id,
};

pub const DISPLAY_CARD: KindId = KindId::from_u128(u128::from_be_bytes(*b"company/readonly"));
pub const TEXT_CARD: KindId = KindId::from_u128(u128::from_be_bytes(*b"company/textcard"));
pub const CONTENT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum CompanyContent {
    Employee(Box<EmployeeNode>),
    Reference(EmployeeId),
    Organization(Box<CompanyMeta>),
    Document(DocumentNode),
    Skill(Box<SkillDocument>),
    Project(Box<ProjectNode>),
    Department(Box<DepartmentNode>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentError {
    UnsupportedVersion(u32),
    MismatchedBehavior,
    UnsupportedData,
    ReadOnly,
}

impl CompanyContent {
    pub fn read(node: &Node) -> Result<Self, ContentError> {
        Self::decode(node.kind, node.content.version, &node.content.data)
    }

    pub fn content(&self) -> Result<NodeContent, ContentError> {
        Ok(NodeContent::new(CONTENT_VERSION, self.encode()?))
    }

    pub fn field(&self, key: &str) -> Option<&str> {
        match (self, key) {
            (Self::Project(project), "project.description") => Some(&project.description),
            (Self::Skill(skill), "skill.description") => Some(&skill.description),
            (Self::Document(_) | Self::Skill(_), "document.title")
            | (Self::Skill(_), "skill.title")
            | (Self::Project(_), "project.name")
            | (Self::Department(_), "department.name")
            | (Self::Employee(_) | Self::Reference(_) | Self::Organization(_), "employee.name") => {
                Some(self.title())
            }
            _ => None,
        }
    }

    pub fn edit_field(
        doc: &Document,
        id: NodeId,
        key: &str,
        value: String,
    ) -> Option<ResolvedCommand> {
        let node = doc.nodes().get(id)?;
        if node.flags.contains(NodeFlags::LOCKED) {
            return None;
        }
        let mut data = Self::read(node).ok()?;
        if data.field(key)? == value {
            return None;
        }
        match (&mut data, key) {
            (Self::Project(project), "project.description") => project.description = value,
            (Self::Department(department), "department.name") => department.name = value,
            (Self::Skill(skill), "skill.description") => skill.description = value,
            _ => {
                data.set_title(value).ok()?;
            }
        }
        Some(ResolvedCommand::SetNodeContent {
            id,
            content: data.content().ok()?,
            expected_version: doc.version_of(id),
        })
    }

    pub fn kind(&self) -> KindId {
        match self {
            Self::Employee(_) | Self::Reference(_) | Self::Organization(_) | Self::Project(_) => {
                DISPLAY_CARD
            }
            Self::Department(_) => pg_model::GROUP_KIND,
            Self::Document(_) | Self::Skill(_) => TEXT_CARD,
        }
    }

    pub fn employee_id(&self) -> Option<&EmployeeId> {
        match self {
            Self::Employee(employee) => Some(&employee.employee_id),
            Self::Reference(id) => Some(id),
            _ => None,
        }
    }

    fn validate(&self) -> Result<(), ContentError> {
        let (actual, expected) = match self {
            Self::Employee(e) => (e.schema_version, EMPLOYEE_NODE_VERSION),
            Self::Reference(_) => return Ok(()),
            Self::Organization(o) => (o.schema_version, COMPANY_META_VERSION),
            Self::Document(d) => (d.schema_version, DOCUMENT_NODE_VERSION),
            Self::Skill(s) => (s.schema_version, SKILL_DOCUMENT_VERSION),
            Self::Project(p) => (p.schema_version, PROJECT_NODE_VERSION),
            Self::Department(d) => (d.schema_version, DEPARTMENT_NODE_VERSION),
        };
        if actual != expected {
            return Err(ContentError::UnsupportedVersion(actual));
        }
        if let Self::Skill(skill) = self {
            if !valid_skill_id(&skill.skill_id) {
                return Err(ContentError::UnsupportedData);
            }
            if skill
                .resources
                .iter()
                .any(|resource| !valid_resource_path(&resource.path))
            {
                return Err(ContentError::UnsupportedData);
            }
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, ContentError> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|_| ContentError::UnsupportedData)
    }

    pub fn decode(kind: KindId, version: u32, data: &[u8]) -> Result<Self, ContentError> {
        if version != CONTENT_VERSION {
            return Err(ContentError::UnsupportedVersion(version));
        }
        if !matches!(kind, DISPLAY_CARD | TEXT_CARD | pg_model::GROUP_KIND) {
            return Err(ContentError::MismatchedBehavior);
        }
        let content: Self =
            serde_json::from_slice(data).map_err(|_| ContentError::UnsupportedData)?;
        if content.kind() != kind {
            return Err(ContentError::MismatchedBehavior);
        }
        content.validate()?;
        // Nested types supplied by other crates may silently discard unknown fields.
        let raw: serde_json::Value =
            serde_json::from_slice(data).map_err(|_| ContentError::UnsupportedData)?;
        if serde_json::to_value(&content).map_err(|_| ContentError::UnsupportedData)? != raw {
            return Err(ContentError::UnsupportedData);
        }
        Ok(content)
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Employee(e) => &e.profile.name,
            Self::Reference(id) => id.as_str(),
            Self::Organization(o) => &o.root,
            Self::Document(d) => &d.title,
            Self::Skill(s) => &s.document.title,
            Self::Project(p) => &p.name,
            Self::Department(d) => &d.name,
        }
    }

    pub fn set_title(&mut self, title: String) -> Result<bool, ContentError> {
        self.validate()?;
        let current = match self {
            Self::Document(d) => &mut d.title,
            Self::Skill(s) => &mut s.document.title,
            Self::Project(p) => &mut p.name,
            Self::Department(d) => &mut d.name,
            _ => return Err(ContentError::ReadOnly),
        };
        if *current == title {
            return Ok(false);
        }
        *current = title;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
