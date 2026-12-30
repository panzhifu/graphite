use super::*;
use crate::company_workbench::company_tools::{CompanyProfile, CompanyToolRegistry};
use crate::company_workbench::permission_policy::{OrganizationPolicy, PermissionAccess};
use crate::company_workbench::permission_tool::CompanyPermissionContext;
use crate::company_workbench::permissions::CompanyPermissions;
use crate::company_workbench::tool_search::TOOL_SEARCH_NAME;
use pg_agent_core::ToolDispatcher;
use pg_model::{ComponentSchema, KindId, Plugin, PluginToolDescriptor, ValidationError};
use pg_tool_api::ToolExposure;
use serde_json::json;

struct SearchPlugin;

impl Plugin for SearchPlugin {
    fn id(&self) -> &str {
        "plugin.demo"
    }

    fn node_kinds(&self) -> Vec<KindId> {
        Vec::new()
    }

    fn component_schemas(&self) -> Vec<ComponentSchema> {
        Vec::new()
    }

    fn plugin_tools(&self) -> Vec<PluginToolDescriptor> {
        vec![PluginToolDescriptor {
            plugin_id: self.id().into(),
            id: "plugin.demo.search".into(),
            label: "演示搜索".into(),
            description: "Search demo data".into(),
            parameters: json!({
                "type": "object",
                "properties": {"query": {"type": "string", "description": "Search query"}},
                "required": ["query"]
            }),
            risk: "network".into(),
            ..Default::default()
        }]
    }

    fn call_plugin_tool(&self, tool: &str, arguments: &Value) -> Result<Value, ValidationError> {
        if tool != "plugin.demo.search" {
            return Err(ValidationError {
                reason: "unknown tool".into(),
            });
        }
        if arguments["query"] == "bad" {
            return Err(ValidationError {
                reason: "query rejected".into(),
            });
        }
        Ok(json!({"echo": arguments["query"]}))
    }
}

fn registry() -> Arc<PluginRegistry> {
    let mut registry = PluginRegistry::new();
    registry.register(Box::new(SearchPlugin));
    Arc::new(registry)
}

fn context(permissions: CompanyPermissions) -> CompanyPermissionContext {
    CompanyPermissionContext {
        actor: "GH-0001".into(),
        permissions,
        org: OrganizationPolicy::new(),
        workspace: crate::company_workbench::workspace_store::CompanyWorkspace::default(),
        message_depth: 0,
        session_events: None,
    }
}

#[test]
fn plugin_tools_share_schema_search_and_capability_gate() {
    let registry = Arc::new(CompanyToolRegistry::with_plugin_registry(registry()));
    let operator = PermissionAccess::operator();
    let resolved = registry.resolve(CompanyProfile::Boss, &operator);
    let spec = resolved
        .specs()
        .iter()
        .find(|spec| spec.name == "plugin.demo.search")
        .expect("plugin tool must be in unified resolved set");
    assert_eq!(spec.risk, ToolRisk::Network);
    assert_eq!(spec.exposure(), ToolExposure::Deferred);
    assert_eq!(spec.meta.category, "plugin");
    assert!(
        spec.meta
            .keywords
            .iter()
            .any(|keyword| keyword == "演示搜索")
    );

    let dispatcher = registry.dispatcher(
        CompanyProfile::Boss,
        operator,
        context(CompanyPermissions::in_memory().unwrap()),
    );
    let found = dispatcher
        .execute(TOOL_SEARCH_NAME, &json!({"query": "演示搜索"}))
        .unwrap();
    assert!(found.contains("plugin.demo.search"), "{found}");
    let plugin_dispatcher = registry.dispatcher(
        CompanyProfile::Boss,
        PermissionAccess::operator(),
        context(CompanyPermissions::in_memory().unwrap()),
    );
    let found_plugin = plugin_dispatcher
        .execute(TOOL_SEARCH_NAME, &json!({"query": "插件"}))
        .unwrap();
    assert!(
        found_plugin.contains("plugin.demo.search"),
        "{found_plugin}"
    );
    assert!(
        dispatcher
            .specs()
            .iter()
            .any(|spec| spec.name == "plugin.demo.search")
    );
    assert_eq!(
        dispatcher
            .execute("plugin.demo.search", &json!({"query": "rust"}))
            .unwrap(),
        r#"{"echo":"rust"}"#
    );

    let denied = PermissionAccess {
        principal: "GH-0001".into(),
        is_operator: false,
        capabilities: Default::default(),
    };
    let resolved = registry.resolve(CompanyProfile::Boss, &denied);
    assert!(
        !resolved
            .specs()
            .iter()
            .any(|spec| spec.name == "plugin.demo.search")
    );
}

#[test]
fn plugin_calls_write_audit_and_surface_errors() {
    let root = tempfile::tempdir().unwrap();
    let db_dir = root.path().join("agent-company");
    std::fs::create_dir_all(&db_dir).unwrap();
    let db = db_dir.join("agent_company.db");
    CompanyPermissions::open(&db).unwrap();
    let permissions = CompanyPermissions::open(&db).unwrap();
    let registry = Arc::new(CompanyToolRegistry::with_plugin_registry(registry()));
    let dispatcher = registry.dispatcher(
        CompanyProfile::Boss,
        PermissionAccess::operator(),
        context(permissions),
    );
    dispatcher
        .execute(TOOL_SEARCH_NAME, &json!({"query": "plugin.demo.search"}))
        .unwrap();
    assert!(
        dispatcher
            .execute("plugin.demo.search", &json!({"query": "bad"}))
            .unwrap_err()
            .to_string()
            .contains("query rejected")
    );
    assert_eq!(
        dispatcher
            .execute("plugin.demo.search", &json!({"query": "ok"}))
            .unwrap(),
        r#"{"echo":"ok"}"#
    );
    let permissions = CompanyPermissions::open(&db).unwrap();
    let audit: Vec<_> = permissions
        .audit(10)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.action == "plugin.tool.call")
        .collect();
    assert_eq!(audit.len(), 2);
    assert!(
        audit
            .iter()
            .all(|entry| entry.target == "plugin.demo.search")
    );
    assert!(
        audit
            .iter()
            .any(|entry| entry.detail.as_deref() == Some("ok"))
    );
    assert!(
        audit
            .iter()
            .any(|entry| entry.detail.as_deref() == Some("error"))
    );
}

#[test]
fn loads_bundled_web_search_plugin_into_unified_search() {
    let root = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/web-search");
    let target = root.path().join("plugins/web-search");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::copy(source.join("plugin.toml"), target.join("plugin.toml")).unwrap();
    std::fs::copy(source.join("plugin.wat"), target.join("plugin.wat")).unwrap();
    let registry = Arc::new(CompanyToolRegistry::with_plugins(root.path()));
    let spec = registry
        .specs()
        .into_iter()
        .find(|spec| spec.name == "plugin.web-search.search")
        .expect("web search tool must be registered");
    assert_eq!(spec.risk, ToolRisk::Network);
    assert_eq!(spec.parameters["required"][0], "query");
    assert_eq!(spec.exposure(), ToolExposure::Deferred);
    let dispatcher = registry.dispatcher(
        CompanyProfile::Boss,
        PermissionAccess::operator(),
        context(CompanyPermissions::in_memory().unwrap()),
    );
    let found = dispatcher
        .execute(TOOL_SEARCH_NAME, &json!({"query": "网络搜索"}))
        .unwrap();
    assert!(found.contains("plugin.web-search.search"), "{found}");
}
