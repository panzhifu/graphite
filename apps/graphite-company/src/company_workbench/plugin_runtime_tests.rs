use super::*;
use pg_model::{ComponentSchema, KindId, Plugin, PluginToolDescriptor, ValidationError};
use serde_json::json;

struct InnerDispatcher;

impl ToolDispatcher for InnerDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "company.demo".into(),
            description: "Inner".into(),
            parameters: json!({"type": "object"}),
            risk: ToolRisk::ReadOnly,
        }]
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        (name == "company.demo").then_some(ToolRisk::ReadOnly)
    }

    fn execute(&self, name: &str, _: &Value) -> AgentResult<String> {
        if name == "company.demo" {
            Ok("inner".into())
        } else {
            Err(AgentError::UnknownTool(name.into()))
        }
    }
}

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
            label: "Search".into(),
            description: "Search demo".into(),
            parameters: json!({
                "type": "object",
                "properties": {"query": {"type": "string"}},
                "required": ["query"]
            }),
            risk: "network".into(),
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

#[test]
fn specs_and_execution_require_capability() {
    let mut permissions = CompanyPermissions::in_memory().unwrap();
    permissions
        .set_employee_level("operator", "GH-0001", 3)
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let allowed = PluginToolDispatcher::from_registry(
        InnerDispatcher,
        registry(),
        "GH-0001",
        root.path(),
        true,
    );
    let specs = allowed.specs();
    assert!(specs.iter().any(|spec| spec.name == "company.demo"));
    let search = specs
        .iter()
        .find(|spec| spec.name == "plugin.demo.search")
        .unwrap();
    assert_eq!(search.risk, ToolRisk::Network);
    assert!(allowed.allows("plugin.demo.search", &json!({"query": "rust"})));
    assert_eq!(
        allowed
            .execute("plugin.demo.search", &json!({"query": "rust"}))
            .unwrap(),
        r#"{"echo":"rust"}"#
    );
    assert_eq!(
        allowed.execute("company.demo", &json!({})).unwrap(),
        "inner"
    );

    let denied = PluginToolDispatcher::from_registry(
        InnerDispatcher,
        registry(),
        "GH-0001",
        root.path(),
        false,
    );
    assert!(
        denied
            .specs()
            .iter()
            .all(|spec| spec.name != "plugin.demo.search")
    );
    assert!(!denied.allows("plugin.demo.search", &json!({"query": "rust"})));
    assert!(
        denied
            .execute("plugin.demo.search", &json!({"query": "rust"}))
            .unwrap_err()
            .to_string()
            .contains("company.plugin.use")
    );
}

#[test]
fn plugin_calls_write_audit_and_surface_errors() {
    let root = tempfile::tempdir().unwrap();
    let db_dir = root.path().join("agent-company");
    std::fs::create_dir_all(&db_dir).unwrap();
    let db = db_dir.join("agent_company.db");
    let mut permissions = CompanyPermissions::open(&db).unwrap();
    permissions
        .set_employee_level("operator", "GH-0001", 3)
        .unwrap();
    let dispatcher = PluginToolDispatcher::from_registry(
        InnerDispatcher,
        registry(),
        "GH-0001",
        root.path(),
        true,
    );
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
fn loads_bundled_web_search_plugin_from_config_root() {
    let root = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/web-search");
    let target = root.path().join("plugins/web-search");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::copy(source.join("plugin.toml"), target.join("plugin.toml")).unwrap();
    std::fs::copy(source.join("plugin.wat"), target.join("plugin.wat")).unwrap();
    let dispatcher = PluginToolDispatcher::load(InnerDispatcher, root.path(), "GH-0001", true);
    let specs = dispatcher.specs();
    let search = specs
        .iter()
        .find(|spec| spec.name == "plugin.web-search.search")
        .expect("web search tool must be visible");
    assert_eq!(search.risk, ToolRisk::Network);
    assert_eq!(search.parameters["required"][0], "query");
    assert!(dispatcher.allows("plugin.web-search.search", &json!({"query": "rust"})));
}
