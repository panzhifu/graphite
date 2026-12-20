//! Project (剧目) manifest: a named container for multiple canvas documents
//! and an asset library. Stored as versioned JSON at `project.json`.

use pg_error::{AppError, AppResult, ErrorCode};
use serde::{Deserialize, Serialize};

use crate::{DocumentId, ProjectId};

/// Version of the JSON manifest format. Strictly checked on load.
pub const PROJECT_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectManifest {
    pub format_version: u32,
    pub id: ProjectId,
    pub name: String,
    /// Ordered canvas identities; each maps to `canvases/<id>.graphite`.
    pub canvas_ids: Vec<DocumentId>,
    pub active_canvas: Option<DocumentId>,
    /// Unix timestamp seconds at creation / last update.
    pub created_at: u64,
    pub updated_at: u64,
}

impl ProjectManifest {
    pub fn new(id: ProjectId, name: impl Into<String>, now: u64) -> Self {
        Self {
            format_version: PROJECT_FORMAT_VERSION,
            id,
            name: name.into(),
            canvas_ids: Vec::new(),
            active_canvas: None,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn add_canvas(&mut self, id: DocumentId, now: u64) {
        if !self.canvas_ids.contains(&id) {
            self.canvas_ids.push(id);
        }
        self.active_canvas = Some(id);
        self.updated_at = now;
    }

    pub fn remove_canvas(&mut self, id: DocumentId, now: u64) {
        self.canvas_ids.retain(|existing| *existing != id);
        if self.active_canvas == Some(id) {
            self.active_canvas = self.canvas_ids.first().copied();
        }
        self.updated_at = now;
    }

    pub fn to_json(&self) -> AppResult<String> {
        serde_json::to_string_pretty(self).map_err(|error| {
            AppError::operation_failed("failed to serialize project manifest").with_source(error)
        })
    }

    pub fn from_json(input: &str) -> AppResult<Self> {
        let manifest: Self = serde_json::from_str(input).map_err(|error| {
            AppError::new(
                ErrorCode::ProjectCorrupted,
                "failed to parse project manifest",
            )
            .with_source(error)
        })?;
        if manifest.format_version != PROJECT_FORMAT_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "unsupported project format version {}",
                    manifest.format_version
                ),
            )
            .with_field("format_version", manifest.format_version.to_string())
            .with_field("expected_version", PROJECT_FORMAT_VERSION.to_string()));
        }
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_json_round_trip() {
        let mut manifest = ProjectManifest::new(ProjectId::new(), "测试剧目", 100);
        let canvas = DocumentId::new();
        manifest.add_canvas(canvas, 200);
        let json = manifest.to_json().unwrap();
        let decoded = ProjectManifest::from_json(&json).unwrap();
        assert_eq!(decoded, manifest);
        assert_eq!(decoded.active_canvas, Some(canvas));
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let mut manifest = ProjectManifest::new(ProjectId::new(), "x", 0);
        manifest.format_version = PROJECT_FORMAT_VERSION + 1;
        let json = manifest.to_json().unwrap();
        assert!(ProjectManifest::from_json(&json).is_err());
    }

    #[test]
    fn removing_active_canvas_selects_first_remaining() {
        let mut manifest = ProjectManifest::new(ProjectId::new(), "x", 0);
        let first = DocumentId::new();
        let second = DocumentId::new();
        manifest.add_canvas(first, 0);
        manifest.add_canvas(second, 0);
        manifest.remove_canvas(second, 0);
        assert_eq!(manifest.active_canvas, Some(first));
    }
}
