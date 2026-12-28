//! Verifies the bundled web-search plugin manifest, ABI and live search path.

use pg_model::PluginRegistry;
use pg_plugin_host::PluginCatalog;
use std::path::{Path, PathBuf};

fn bundled_plugins_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins")
        .canonicalize()
        .unwrap()
}

#[test]
fn bundled_web_search_plugin_loads_and_declares_tool() {
    let catalog = PluginCatalog::new(bundled_plugins_dir());
    let plugins = catalog.list().unwrap();
    let plugin = plugins
        .into_iter()
        .find(|plugin| plugin.manifest.id == "plugin.web-search")
        .expect("bundled web-search plugin must be visible");
    assert!(plugin.enabled);
    assert!(plugin.manifest.capabilities.network);
    assert_eq!(plugin.tools, vec!["plugin.web-search.search"]);
    assert!(matches!(
        plugin.status,
        pg_plugin_host::PluginStatus::Loaded
    ));

    let registry = catalog.build_registry(PluginRegistry::new()).unwrap();
    let tool = registry
        .plugin_tool("plugin.web-search.search")
        .expect("search tool must be registered");
    assert_eq!(tool.risk, "network");
    assert_eq!(tool.parameters["required"][0], "query");
}

#[test]
#[ignore = "performs a live Bing network request"]
fn bundled_web_search_plugin_performs_live_search() {
    let registry = PluginCatalog::new(bundled_plugins_dir())
        .build_registry(PluginRegistry::new())
        .unwrap();
    let result = registry
        .call_plugin_tool(
            "plugin.web-search.search",
            &serde_json::json!({"query": "Rust programming language", "limit": 3}),
        )
        .unwrap()
        .unwrap();
    println!("{result:#}");
    assert_eq!(result["provider"], "bing");
    assert!(result["count"].as_u64().unwrap_or(0) >= 1);
    assert!(
        result["results"][0]["url"]
            .as_str()
            .unwrap()
            .starts_with("http")
    );
}
