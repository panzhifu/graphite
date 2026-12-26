//! Native company document tools backed by the persistent company documents
//! canvas (`agent-company/company_documents.graphite`).

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_error::AppError;
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::ledger::TaskLedger;
use super::permission_tool::CompanyPermissionContext;
use super::sqlite_task_repository::SqliteTaskRepository;
use super::workspace_store::{CompanyDocument, CompanyDocuments, parse_document_id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentOp {
    Query,
    Create,
    Update,
    Delete,
}

impl DocumentOp {
    pub const ALL: [Self; 4] = [Self::Query, Self::Create, Self::Update, Self::Delete];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.document.query",
            Self::Create => "company.document.create",
            Self::Update => "company.document.update",
            Self::Delete => "company.document.delete",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query => "company.document.read",
            Self::Create => "company.document.create",
            Self::Update => "company.document.update",
            Self::Delete => "company.document.delete",
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query => ToolRisk::ReadOnly,
            Self::Create | Self::Update | Self::Delete => ToolRisk::Write,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "List company documents or read one company Markdown document by its document_id. Company documents are stored in the application data directory, never in project repositories."
            }
            Self::Create => {
                "Create a company Markdown document in the company document canvas. Returns the new document_id, version and Markdown."
            }
            Self::Update => {
                "Replace a company document's Markdown content. Pass expected_version to guard against stale writes."
            }
            Self::Delete => "Delete a company document node from the company document canvas.",
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "read"]},
                    "document_id": {"type": "string", "description": "Document node id for action=read."},
                    "query": {"type": "string", "description": "Optional case-insensitive title/content filter for action=list."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            Self::Create => json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string", "description": "Optional title; prepended as an H1 heading when Markdown has no heading."},
                    "markdown": {"type": "string", "description": "Document body in Markdown."}
                },
                "required": ["markdown"],
                "additionalProperties": false
            }),
            Self::Update => json!({
                "type": "object",
                "properties": {
                    "document_id": {"type": "string"},
                    "markdown": {"type": "string", "description": "New full Markdown content."},
                    "expected_version": {"type": "integer", "minimum": 0, "description": "Optional optimistic version guard."}
                },
                "required": ["document_id", "markdown"],
                "additionalProperties": false
            }),
            Self::Delete => json!({
                "type": "object",
                "properties": {"document_id": {"type": "string"}},
                "required": ["document_id"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct DocumentTool {
    op: DocumentOp,
}

impl DocumentTool {
    pub fn all() -> Vec<Self> {
        DocumentOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: DocumentOp) -> Self {
        Self { op }
    }
}

impl Tool<CompanyPermissionContext> for DocumentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.op.name().into(),
            description: self.op.description().into(),
            parameters: self.op.parameters(),
            risk: self.op.risk(),
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        execute(ctx, self.op, arguments)
    }
}

fn execute(
    ctx: &mut CompanyPermissionContext,
    op: DocumentOp,
    arguments: &Value,
) -> AgentResult<String> {
    let object = arguments
        .as_object()
        .ok_or_else(|| invalid("arguments must be an object"))?;
    let value = match op {
        DocumentOp::Query => {
            check_keys(object, &["action", "document_id", "query"])?;
            match required_str(object, "action")? {
                "list" => {
                    let query = object
                        .get("query")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|query| !query.is_empty())
                        .map(str::to_lowercase);
                    let documents = ctx
                        .workspace
                        .open_documents()
                        .and_then(|docs| docs.list())
                        .map_err(tool_error)?;
                    let documents: Vec<_> = documents
                        .into_iter()
                        .filter(|doc| {
                            query.as_ref().is_none_or(|needle| {
                                doc.title.to_lowercase().contains(needle)
                                    || doc.markdown.to_lowercase().contains(needle)
                            })
                        })
                        .map(summary_json)
                        .collect();
                    json!({"documents": documents})
                }
                "read" => {
                    require_keys(object, &["document_id"])?;
                    let id = parse_document_id(required_str(object, "document_id")?)
                        .map_err(tool_error)?;
                    let doc = open_docs(ctx)?.read(id).map_err(tool_error)?;
                    json!({"document": document_json(&doc)})
                }
                _ => return Err(invalid("unsupported action")),
            }
        }
        DocumentOp::Create => {
            check_keys(object, &["title", "markdown"])?;
            require_keys(object, &["markdown"])?;
            let markdown = required_str(object, "markdown")?;
            let title = optional_str(object, "title")?;
            let doc = open_docs(ctx)?
                .create(title, markdown)
                .map_err(tool_error)?;
            json!({"document": document_json(&doc)})
        }
        DocumentOp::Update => {
            check_keys(object, &["document_id", "markdown", "expected_version"])?;
            require_keys(object, &["document_id", "markdown"])?;
            let id = parse_document_id(required_str(object, "document_id")?).map_err(tool_error)?;
            let markdown = required_str(object, "markdown")?;
            let expected =
                match object.get("expected_version") {
                    None | Some(Value::Null) => None,
                    Some(value) => Some(value.as_u64().ok_or_else(|| {
                        invalid("expected_version must be a non-negative integer")
                    })?),
                };
            let doc = open_docs(ctx)?
                .update(id, markdown, expected)
                .map_err(tool_error)?;
            json!({"document": document_json(&doc)})
        }
        DocumentOp::Delete => {
            check_keys(object, &["document_id"])?;
            require_keys(object, &["document_id"])?;
            let id = parse_document_id(required_str(object, "document_id")?).map_err(tool_error)?;
            let mut docs = open_docs(ctx)?;
            let reference = docs.reference(id).map_err(tool_error)?;
            ensure_not_referenced(ctx, reference)?;
            let reference = docs.delete(id).map_err(tool_error)?;
            json!({
                "deleted": id.to_string(),
                "document_id": id.to_string(),
                "canvas_id": reference.canvas_id.to_string()
            })
        }
    };
    serde_json::to_string(&value).map_err(|error| invalid(&format!("serialize result: {error}")))
}

fn open_docs(ctx: &CompanyPermissionContext) -> AgentResult<CompanyDocuments> {
    ctx.workspace.open_documents().map_err(tool_error)
}

fn ensure_not_referenced(
    ctx: &CompanyPermissionContext,
    reference: graphite_company_model::CanvasRef,
) -> AgentResult<()> {
    let path = ctx.workspace.database_path().map_err(tool_error)?;
    if !path.exists() {
        return Ok(());
    }
    let ledger = TaskLedger::new(SqliteTaskRepository::open(&path).map_err(tool_error)?);
    for task in ledger.list().map_err(tool_error)? {
        if !task.status().is_terminal() && task.document_references().contains(&reference) {
            return Err(tool_error(
                AppError::new(
                    pg_error::ErrorCode::CommandRejected,
                    format!("document is referenced by active task {}", task.id()),
                )
                .with_field("task_id", task.id().to_string())
                .with_field("document_id", reference.node_id.to_string()),
            ));
        }
    }
    Ok(())
}

fn summary_json(doc: CompanyDocument) -> Value {
    json!({
        "document_id": doc.document_id.to_string(),
        "canvas_id": doc.canvas_id.to_string(),
        "title": doc.title,
        "version": doc.version
    })
}

fn document_json(doc: &CompanyDocument) -> Value {
    json!({
        "document_id": doc.document_id.to_string(),
        "canvas_id": doc.canvas_id.to_string(),
        "title": doc.title,
        "markdown": doc.markdown,
        "version": doc.version
    })
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid("unexpected argument field"));
    }
    Ok(())
}

fn require_keys(object: &Map<String, Value>, keys: &[&str]) -> AgentResult<()> {
    for key in keys {
        if !object.contains_key(*key) {
            return Err(invalid(&format!("missing required field `{key}`")));
        }
    }
    Ok(())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn optional_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<Option<&'a str>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.trim())),
        Some(_) => Err(invalid(&format!("{key} must be a non-empty string"))),
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("company.document: {message}"))
}

fn tool_error(error: AppError) -> AgentError {
    AgentError::ToolFailed {
        name: "company.document".into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::company_tools::{CompanyProfile, CompanyRuntime};
    use pg_tool_runtime::ToolRegistry;

    fn execute(
        runtime: &CompanyRuntime,
        registry: &ToolRegistry<CompanyPermissionContext, PermissionAccess>,
        ctx: &mut CompanyPermissionContext,
        name: &str,
        arguments: Value,
    ) -> AgentResult<String> {
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        registry.execute(&runtime.access, name, ctx, &call, &arguments)
    }

    use crate::company_workbench::permission_policy::PermissionAccess;

    #[test]
    fn document_tools_create_read_update_list_delete_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
        let registry = runtime.registry.clone();
        let mut ctx = CompanyRuntime::open_at(dir.path(), "GH-0001")
            .unwrap()
            .context;
        let created = execute(
            &runtime,
            registry.runtime(),
            &mut ctx,
            "company.document.create",
            json!({"title": "入职手册", "markdown": "欢迎加入公司。"}),
        )
        .unwrap();
        let created: Value = serde_json::from_str(&created).unwrap();
        let id = created["document"]["document_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let doc = registry
            .runtime()
            .output("company.document.create")
            .unwrap();
        assert_eq!(doc.schema["type"], "object");
        let read = execute(
            &runtime,
            registry.runtime(),
            &mut ctx,
            "company.document.query",
            json!({"action": "read", "document_id": id}),
        )
        .unwrap();
        let read: Value = serde_json::from_str(&read).unwrap();
        assert_eq!(read["document"]["title"], "入职手册");
        assert!(
            read["document"]["markdown"]
                .as_str()
                .unwrap()
                .contains("欢迎加入公司")
        );
        let updated = execute(
            &runtime,
            registry.runtime(),
            &mut ctx,
            "company.document.update",
            json!({"document_id": id, "markdown": "# 入职手册\n\n新版内容", "expected_version": 2}),
        )
        .unwrap();
        let updated: Value = serde_json::from_str(&updated).unwrap();
        assert_eq!(updated["document"]["version"], 3);
        let stale = execute(
            &runtime,
            registry.runtime(),
            &mut ctx,
            "company.document.update",
            json!({"document_id": id, "markdown": "# 旧版", "expected_version": 2}),
        );
        assert!(stale.is_err());
        let list = execute(
            &runtime,
            registry.runtime(),
            &mut ctx,
            "company.document.query",
            json!({"action": "list", "query": "新版"}),
        )
        .unwrap();
        let list: Value = serde_json::from_str(&list).unwrap();
        assert_eq!(list["documents"].as_array().unwrap().len(), 1);
        // Reopen from disk to verify persistence.
        let reopened = ctx.workspace.open_documents().unwrap();
        assert_eq!(reopened.list().unwrap().len(), 1);
        let deleted = execute(
            &runtime,
            registry.runtime(),
            &mut ctx,
            "company.document.delete",
            json!({"document_id": id}),
        )
        .unwrap();
        assert!(deleted.contains("deleted"));
        assert!(
            ctx.workspace
                .open_documents()
                .unwrap()
                .list()
                .unwrap()
                .is_empty()
        );
        assert_eq!(runtime.profile, CompanyProfile::Boss);
    }
}
