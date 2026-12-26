//! Maps employee skill ids to company Markdown documents.
//!
//! Skills remain stable slugs in the employee overview (`profile.skills`);
//! their readable content lives as a regular document in
//! `agent-company/company_documents.graphite`, linked by
//! `company_skill_documents` in `agent_company.db`.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::NodeId;
use rusqlite::{Connection, OptionalExtension, params};

use super::workspace_store::{CompanyDocument, CompanyWorkspace};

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
    let valid = !skill_id.is_empty()
        && skill_id.len() <= 64
        && skill_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !skill_id.starts_with('-')
        && !skill_id.ends_with('-')
        && !skill_id.contains("--");
    if !valid {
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

/// Find or create the Markdown document backing `skill_id`.
///
/// Existing documents are never overwritten. A missing/stale mapping creates a
/// placeholder document that can later be edited through the document panel or
/// company document tools.
pub fn ensure_document(
    config_root: &Path,
    skill_id: &str,
    label: Option<&str>,
) -> AppResult<CompanyDocument> {
    validate_skill_id(skill_id)?;
    let workspace = CompanyWorkspace::new(config_root);
    let mapped = document_id(config_root, skill_id)?;
    if let Some(id) = mapped
        && let Ok(doc) = workspace.open_documents().and_then(|docs| docs.read(id))
    {
        return Ok(doc);
    }
    let title = label
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .unwrap_or(skill_id);
    let markdown = format!(
        "# {title}\n\n- Skill ID：`{skill_id}`\n\n## 说明\n\n待补充该 Skill 的方法与使用说明。\n"
    );
    let mut docs = workspace.open_documents()?;
    let document = docs.create(Some(title), &markdown)?;
    let connection = open_connection(&workspace)?;
    store_mapping(&connection, skill_id, document.document_id)?;
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_document_reuses_mapping_and_recreates_missing_document() {
        let dir = tempfile::tempdir().unwrap();
        let first =
            ensure_document(dir.path(), "rust-best-practices", Some("Rust 工程实践")).unwrap();
        assert_eq!(first.title, "Rust 工程实践");
        assert!(first.markdown.contains("rust-best-practices"));
        assert_eq!(
            document_id(dir.path(), "rust-best-practices").unwrap(),
            Some(first.document_id)
        );
        let second = ensure_document(dir.path(), "rust-best-practices", Some("新名字")).unwrap();
        assert_eq!(second.document_id, first.document_id);
        assert_eq!(second.title, "Rust 工程实践");
        // Removing the underlying document invalidates the mapping and is
        // repaired on the next ensure call.
        let workspace = CompanyWorkspace::new(dir.path());
        workspace
            .open_documents()
            .unwrap()
            .delete(first.document_id)
            .unwrap();
        let recreated =
            ensure_document(dir.path(), "rust-best-practices", Some("Rust 工程实践")).unwrap();
        assert_ne!(recreated.document_id, first.document_id);
        assert_eq!(
            document_id(dir.path(), "rust-best-practices").unwrap(),
            Some(recreated.document_id)
        );
        assert!(ensure_document(dir.path(), "Bad Id", None).is_err());
    }
}
