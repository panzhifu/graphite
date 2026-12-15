//! Real-file feature check: install a WASM module, enable/disable it, and
//! verify the rebuilt registry reflects the on-disk state.

use pg_model::PluginRegistry;
use pg_plugin_host::PluginCatalog;
use std::fs;

#[test]
fn install_then_toggle_then_remove_changes_live_registry() {
    let root = std::env::temp_dir().join(format!("graphite-plugin-real-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let wasm = root.join("demo.wasm");
    fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
    let catalog = PluginCatalog::new(root.join("plugins"));

    let manifest = catalog.install(&wasm, "Demo").unwrap();
    println!("installed: {} (module={})", manifest.id, manifest.module);
    let installed = catalog.list().unwrap();
    assert_eq!(installed.len(), 1);
    println!("listed: {:?}", installed[0].status);

    let registry = catalog.build_registry(PluginRegistry::new()).unwrap();
    assert_eq!(registry.len(), 1);
    println!("registry after install: {} plugin(s)", registry.len());

    catalog.set_enabled("plugin.demo", false).unwrap();
    let registry = catalog.build_registry(PluginRegistry::new()).unwrap();
    assert_eq!(registry.len(), 0);
    println!("registry after disable: {} plugin(s)", registry.len());

    catalog.set_enabled("plugin.demo", true).unwrap();
    let registry = catalog.build_registry(PluginRegistry::new()).unwrap();
    assert_eq!(registry.len(), 1);
    println!("registry after re-enable: {} plugin(s)", registry.len());

    catalog.remove("plugin.demo").unwrap();
    assert!(catalog.list().unwrap().is_empty());
    println!("after remove: 0 installed");
    let _ = fs::remove_dir_all(&root);
}
