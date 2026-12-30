//! Native company document tools backed by the persistent company documents
//! canvas (`agent-company/company_documents.graphite`).

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_error::AppError;
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::canvas_task_repository::CanvasTaskRepository;
use super::ledger::TaskLedger;
use super::permission_tool::CompanyPermissionContext;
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
                "List company documents or read one company Markdown document by its company document_id. Company documents live in the company_documents canvas, never in project repositories. Skill documents (IDs returned by company.skill.search as skill_document_id) belong to the skills canvas: use company.skill.load(skill_id=...) or company.skill.read_file instead."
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
                    "action": {"type": "string", "enum": ["list", "read"], "description": "list: list/filter company documents; read: read one company document by company document_id."},
                    "document_id": {"type": "string", "description": "Company document node id for action=read. Do not pass a skill_document_id from company.skill.search; use company.skill.load(skill_id=...) for skills."},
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

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum DocumentArgs {
    Query(DocumentQueryArgs),
    Create(DocumentCreateArgs),
    Update(DocumentUpdateArgs),
    Delete(DocumentDeleteArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocumentQueryArgs {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocumentCreateArgs {
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocumentUpdateArgs {
    pub document_id: String,
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocumentDeleteArgs {
    pub document_id: String,
}

impl Tool<CompanyPermissionContext> for DocumentTool {
    type Args = DocumentArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        self.op.parameters()
    }

    fn risk(&self) -> ToolRisk {
        self.op.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<DocumentArgs> {
        match self.op {
            DocumentOp::Query => serde_json::from_value::<DocumentQueryArgs>(arguments)
                .map(DocumentArgs::Query)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            DocumentOp::Create => serde_json::from_value::<DocumentCreateArgs>(arguments)
                .map(DocumentArgs::Create)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            DocumentOp::Update => serde_json::from_value::<DocumentUpdateArgs>(arguments)
                .map(DocumentArgs::Update)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            DocumentOp::Delete => serde_json::from_value::<DocumentDeleteArgs>(arguments)
                .map(DocumentArgs::Delete)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: DocumentArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match args {
            DocumentArgs::Query(args) => query(ctx, &args)?,
            DocumentArgs::Create(args) => {
                let markdown = args.markdown.trim();
                if markdown.is_empty() {
                    return Err(invalid("markdown must be a non-empty string"));
                }
                let title = args
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|title| !title.is_empty());
                let doc = open_docs(ctx)?
                    .create(title, markdown)
                    .map_err(tool_error)?;
                json!({"document": document_json(&doc)})
            }
            DocumentArgs::Update(args) => {
                let id = parse_document_id(args.document_id.trim()).map_err(tool_error)?;
                let markdown = args.markdown.trim();
                if markdown.is_empty() {
                    return Err(invalid("markdown must be a non-empty string"));
                }
                let doc = open_docs(ctx)?
                    .update(id, markdown, args.expected_version)
                    .map_err(tool_error)?;
                json!({"document": document_json(&doc)})
            }
            DocumentArgs::Delete(args) => {
                let id = parse_document_id(args.document_id.trim()).map_err(tool_error)?;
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
        Ok(ToolOutput::json(value))
    }
}

fn query(ctx: &CompanyPermissionContext, args: &DocumentQueryArgs) -> AgentResult<Value> {
    match args.action.trim() {
        "list" => {
            let query = args
                .query
                .as_deref()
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
            Ok(json!({"documents": documents}))
        }
        "read" => {
            let id = args
                .document_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| invalid("document_id must be a non-empty string"))?;
            let id = parse_document_id(id).map_err(tool_error)?;
            let docs = open_docs(ctx)?;
            let doc = match docs.read(id) {
                Ok(doc) => doc,
                Err(error) => {
                    if let Ok(Some(skill_id)) =
                        super::skill_store::skill_id_by_document(&ctx.workspace.config_root, id)
                    {
                        return Err(invalid(format!(
                            "document_id {id} is a skill document (skill_id={skill_id}), not a company document; use company.skill.load(skill_id=\"{skill_id}\") or company.skill.read_file instead"
                        )));
                    }
                    return Err(tool_error(error));
                }
            };
            Ok(json!({"document": document_json(&doc)}))
        }
        _ => Err(invalid("unsupported action; valid actions: list, read")),
    }
}

fn open_docs(ctx: &CompanyPermissionContext) -> AgentResult<CompanyDocuments> {
    ctx.workspace.open_documents().map_err(tool_error)
}

fn ensure_not_referenced(
    ctx: &CompanyPermissionContext,
    reference: graphite_company_model::CanvasRef,
) -> AgentResult<()> {
    let repository = CanvasTaskRepository::open_in_workspace(&ctx.workspace).map_err(tool_error)?;
    let ledger = TaskLedger::new(repository);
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

fn invalid(message: impl Into<String>) -> AgentError {
    AgentError::InvalidArguments(format!("company.document: {}", message.into()))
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
    fn document_query_rejects_skill_document_id_with_skill_load_hint() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
        let registry = runtime.registry.clone();
        let mut ctx = CompanyRuntime::open_at(dir.path(), "GH-0001")
            .unwrap()
            .context;
        let skill = crate::company_workbench::skill_store::create_local_skill(
            dir.path(),
            "demo-skill",
            "演示技能",
            "演示描述",
            "# 演示技能",
        )
        .unwrap();
        let error = execute(
            &runtime,
            registry.runtime(),
            &mut ctx,
            "company.document.query",
            json!({"action": "read", "document_id": skill.document_id.to_string()}),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("skill document"), "{error}");
        assert!(error.contains("demo-skill"), "{error}");
        assert!(error.contains("company.skill.load"), "{error}");
    }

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
