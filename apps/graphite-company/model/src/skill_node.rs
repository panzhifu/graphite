use serde::{Deserialize, Serialize};

use crate::DocumentNode;

/// Current schema version of a [`SkillDocument`] payload.
pub const SKILL_DOCUMENT_VERSION: u32 = 1;

/// A skill stored as a specialized document node on the company skills canvas.
///
/// The `document` field reuses the regular document title and Markdown body so
/// skills render and edit like documents. `skill_id` and metadata remain
/// structured so the runtime can validate, enable, and audit installed skills.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillDocument {
    pub schema_version: u32,
    pub skill_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    pub document: DocumentNode,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_uri: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_ref: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub checksum: String,
    /// True when the installed content was edited locally and differs from its source package.
    #[serde(default, skip_serializing_if = "is_false")]
    pub locally_modified: bool,
    /// Company-wide skill visible to every active employee.
    #[serde(default, skip_serializing_if = "is_false")]
    pub global: bool,
    /// Always inject the full skill markdown into eligible employees' prompts.
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_load: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<SkillResource>,
    pub installed_at: i64,
    pub updated_at: i64,
}

/// A resource file bundled with a skill.
///
/// Bytes live in the skills canvas asset store content-addressed by `asset_hash`;
/// the path is relative to the skill package root (`references/...`, `scripts/...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillResource {
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mime: String,
    pub size: u64,
    pub sha256: String,
    pub asset_hash: String,
}

fn default_enabled() -> bool {
    true
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl SkillDocument {
    pub fn new(
        skill_id: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            schema_version: SKILL_DOCUMENT_VERSION,
            skill_id: skill_id.into(),
            description: description.into(),
            version: String::new(),
            document: DocumentNode::new(title),
            enabled: true,
            source_kind: String::new(),
            source_uri: String::new(),
            source_ref: String::new(),
            checksum: String::new(),
            locally_modified: false,
            global: false,
            always_load: false,
            resources: Vec::new(),
            installed_at: 0,
            updated_at: 0,
        }
    }
}

/// Validate the stable skill slug rule shared with the company skill index.
pub fn valid_skill_id(skill_id: &str) -> bool {
    !skill_id.is_empty()
        && skill_id.len() <= 64
        && skill_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !skill_id.starts_with('-')
        && !skill_id.ends_with('-')
        && !skill_id.contains("--")
}

/// Resource paths are relative, slash-separated paths with no traversal or
/// hidden components. Any top-level directory name is allowed.
pub fn valid_resource_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return false;
    }
    let mut components = path.split('/');
    let Some(first) = components.next() else {
        return false;
    };
    if first.is_empty() || first.starts_with('.') {
        return false;
    }
    components.all(|component| {
        !component.is_empty()
            && component != "."
            && component != ".."
            && !component.starts_with('.')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_document_round_trips_and_validates_slug() {
        let skill = SkillDocument::new("rust-best-practices", "Rust 工程实践", "测试技能");
        let json = serde_json::to_string(&skill).unwrap();
        let back: SkillDocument = serde_json::from_str(&json).unwrap();
        assert_eq!(back, skill);
        assert!(back.enabled);
        assert!(valid_skill_id("rust-best-practices"));
        assert!(valid_skill_id("a1-b2"));
        for bad in ["", "Bad", "bad_id", "-bad", "bad-", "bad--id", "技能"] {
            assert!(!valid_skill_id(bad), "{bad}");
        }
    }

    #[test]
    fn older_skill_payload_without_version_or_resources_still_round_trips() {
        let raw = r#"{"type":"skill","value":{"schema_version":1,"skill_id":"legacy-skill","description":"旧技能","document":{"schema_version":1,"title":"旧技能","body":{"blocks":[{"kind":"paragraph","text":"正文"}]}},"enabled":true,"source_kind":"legacy-document","source_uri":"company_documents.graphite","installed_at":1,"updated_at":2}}"#;
        let content =
            crate::CompanyContent::decode(crate::TEXT_CARD, crate::CONTENT_VERSION, raw.as_bytes())
                .unwrap();
        let crate::CompanyContent::Skill(skill) = content else {
            panic!("expected skill");
        };
        assert!(skill.version.is_empty());
        assert!(skill.resources.is_empty());
        let reencoded = crate::CompanyContent::Skill(skill).encode().unwrap();
        assert_eq!(reencoded, raw.as_bytes());
    }
}
