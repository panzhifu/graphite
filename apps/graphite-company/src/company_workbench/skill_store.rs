//! Maps employee skill ids to company skill document nodes.
//!
//! Skills remain stable slugs in the employee overview (`profile.skills`).
//! Their instructions and metadata live as specialized document nodes on the
//! standalone company skills canvas (`agent-company/company_skills.graphite`).
//! Completed installs are linked by `company_skill_documents` in
//! `agent_company.db`.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::NodeId;
use rusqlite::{Connection, OptionalExtension, params};

use super::workspace_store::{CompanyDocument, CompanyWorkspace, SkillDraft};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_skill_documents (
    skill_id TEXT PRIMARY KEY,
    document_id TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
"#;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

fn validate_skill_id(skill_id: &str) -> AppResult<()> {
    if !graphite_company_model::valid_skill_id(skill_id) {
        return Err(invalid(format!("无效的技能编号：{skill_id}")));
    }
    Ok(())
}

fn open_connection(workspace: &CompanyWorkspace) -> AppResult<Connection> {
    let path = workspace.database_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            AppError::new(ErrorCode::StorageIoError, "无法创建公司数据目录").with_source(error)
        })?;
    }
    let connection = Connection::open(&path).map_err(|error| {
        AppError::new(ErrorCode::StorageIoError, "无法打开技能索引库").with_source(error)
    })?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| {
            AppError::new(ErrorCode::StorageIoError, "配置技能索引库失败").with_source(error)
        })?;
    connection.execute_batch(SCHEMA).map_err(|error| {
        AppError::new(ErrorCode::StorageIoError, "初始化技能索引表失败").with_source(error)
    })?;
    Ok(connection)
}

/// Return the mapped document id for `skill_id`, if any.
pub fn document_id(config_root: &Path, skill_id: &str) -> AppResult<Option<NodeId>> {
    validate_skill_id(skill_id)?;
    let workspace = CompanyWorkspace::new(config_root);
    let connection = open_connection(&workspace)?;
    let value: Option<String> = connection
        .query_row(
            "SELECT document_id FROM company_skill_documents WHERE skill_id = ?1",
            params![skill_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| {
            AppError::new(ErrorCode::StorageIoError, "读取技能文档索引失败").with_source(error)
        })?;
    match value {
        Some(value) => NodeId::parse(&value).map(Some).map_err(|error| {
            AppError::new(ErrorCode::ProjectCorrupted, "技能文档索引损坏").with_source(error)
        }),
        None => Ok(None),
    }
}

pub fn bind_document(config_root: &Path, skill_id: &str, document_id: NodeId) -> AppResult<()> {
    validate_skill_id(skill_id)?;
    let workspace = CompanyWorkspace::new(config_root);
    let connection = open_connection(&workspace)?;
    store_mapping(&connection, skill_id, document_id)
}

pub fn remove_mapping(config_root: &Path, skill_id: &str) -> AppResult<Option<NodeId>> {
    let existing = document_id(config_root, skill_id)?;
    let workspace = CompanyWorkspace::new(config_root);
    let connection = open_connection(&workspace)?;
    connection
        .execute(
            "DELETE FROM company_skill_documents WHERE skill_id = ?1",
            params![skill_id],
        )
        .map_err(|error| {
            AppError::new(ErrorCode::StorageIoError, "删除技能文档索引失败").with_source(error)
        })?;
    Ok(existing)
}

fn store_mapping(connection: &Connection, skill_id: &str, document_id: NodeId) -> AppResult<()> {
    let timestamp = now();
    connection
        .execute(
            "INSERT INTO company_skill_documents(skill_id, document_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(skill_id) DO UPDATE SET
                 document_id = excluded.document_id,
                 updated_at = excluded.updated_at",
            params![skill_id, document_id.to_string(), timestamp],
        )
        .map_err(|error| {
            AppError::new(ErrorCode::StorageIoError, "写入技能文档索引失败").with_source(error)
        })?;
    Ok(())
}

/// Read an installed skill from the standalone skills canvas.
pub fn read_skill(config_root: &Path, skill_id: &str) -> AppResult<Option<CompanyDocument>> {
    validate_skill_id(skill_id)?;
    let Some(id) = document_id(config_root, skill_id)? else {
        return Ok(None);
    };
    let workspace = CompanyWorkspace::new(config_root);
    let document = workspace.open_skills()?.read(id)?;
    if !document.is_skill() {
        return Err(
            AppError::new(ErrorCode::ProjectCorrupted, "技能画布中的节点不是技能文档")
                .with_field("skill_id", skill_id),
        );
    }
    Ok(Some(document))
}

/// List skill nodes on the standalone skills canvas.
pub fn list_skills(config_root: &Path) -> AppResult<Vec<CompanyDocument>> {
    let workspace = CompanyWorkspace::new(config_root);
    let mut skills: Vec<CompanyDocument> = workspace
        .open_skills()?
        .list()?
        .into_iter()
        .filter(CompanyDocument::is_skill)
        .collect();
    skills.sort_by(|a, b| {
        a.title
            .cmp(&b.title)
            .then(a.document_id.cmp(&b.document_id))
    });
    Ok(skills)
}

/// Find or create the skill document node backing `skill_id`.
///
/// Existing skill nodes are never overwritten. A missing mapping or missing
/// node creates a placeholder skill node on the standalone skills canvas.
pub fn ensure_skill(
    config_root: &Path,
    skill_id: &str,
    label: Option<&str>,
) -> AppResult<CompanyDocument> {
    validate_skill_id(skill_id)?;
    let workspace = CompanyWorkspace::new(config_root);
    if let Some(id) = document_id(config_root, skill_id)?
        && let Ok(doc) = workspace.open_skills().and_then(|docs| docs.read(id))
        && doc.is_skill()
    {
        return Ok(doc);
    }
    let title = label
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .unwrap_or(skill_id);
    let description = "待补充该 Skill 的方法与使用说明。";
    let markdown = format!(
        "# {title}\n\n- Skill ID：`{skill_id}`\n\n## 说明\n\n待补充该 Skill 的方法与使用说明。\n"
    );
    let mut draft = SkillDraft::local(skill_id, title, description, markdown);
    let timestamp = now();
    draft.installed_at = timestamp;
    draft.updated_at = timestamp;
    let mut docs = workspace.open_skills()?;
    let document = docs.create_skill(draft)?;
    let connection = open_connection(&workspace)?;
    store_mapping(&connection, skill_id, document.document_id)?;
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_skill_reuses_mapping_and_recreates_missing_node() {
        let dir = tempfile::tempdir().unwrap();
        let first = ensure_skill(dir.path(), "rust-best-practices", Some("Rust 工程实践")).unwrap();
        assert_eq!(first.title, "Rust 工程实践");
        assert!(first.markdown.contains("rust-best-practices"));
        let skill = first.skill.as_ref().expect("skill summary");
        assert_eq!(skill.skill_id, "rust-best-practices");
        assert!(skill.enabled);
        assert_eq!(
            document_id(dir.path(), "rust-best-practices").unwrap(),
            Some(first.document_id)
        );
        let second = ensure_skill(dir.path(), "rust-best-practices", Some("新名字")).unwrap();
        assert_eq!(second.document_id, first.document_id);
        assert_eq!(second.title, "Rust 工程实践");
        // Removing the underlying skill node invalidates the mapping and is
        // repaired on the next ensure call.
        let workspace = CompanyWorkspace::new(dir.path());
        workspace
            .open_skills()
            .unwrap()
            .delete(first.document_id)
            .unwrap();
        let recreated =
            ensure_skill(dir.path(), "rust-best-practices", Some("Rust 工程实践")).unwrap();
        assert_ne!(recreated.document_id, first.document_id);
        assert_eq!(
            document_id(dir.path(), "rust-best-practices").unwrap(),
            Some(recreated.document_id)
        );
        assert!(ensure_skill(dir.path(), "Bad Id", None).is_err());
    }

    #[test]
    fn read_skill_ignores_legacy_documents_canvas() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = CompanyWorkspace::new(dir.path());
        let mut documents = workspace.open_documents().unwrap();
        let legacy = documents
            .create(Some("旧技能"), "# 旧技能\n\n旧正文")
            .unwrap();
        let connection = open_connection(&workspace).unwrap();
        store_mapping(&connection, "legacy-skill", legacy.document_id).unwrap();
        drop(connection);

        let error = read_skill(dir.path(), "legacy-skill").unwrap_err();
        assert_eq!(error.code, ErrorCode::UnknownNode);
        let created = ensure_skill(dir.path(), "legacy-skill", Some("旧技能")).unwrap();
        assert!(created.is_skill());
        assert_ne!(created.document_id, legacy.document_id);
        let loaded = read_skill(dir.path(), "legacy-skill").unwrap().unwrap();
        assert_eq!(loaded.document_id, created.document_id);
        assert!(loaded.is_skill());
        assert_eq!(
            document_id(dir.path(), "legacy-skill").unwrap(),
            Some(created.document_id)
        );
    }
}
