//! Tests for the WASM plugin runtime.

use super::*;
use pg_model::{Attributes, Color, NodeId, PluginRegistry, Transform2D};

fn node_view() -> NodeView {
    NodeView {
        id: NodeId::from_u128(1),
        kind: KindId::from_u128(1),
        transform: Transform2D::identity(),
        hidden: false,
        locked: false,
        attributes: Attributes::new(),
        content: Default::default(),
        tags: Vec::new(),
        components: vec![],
    }
}

/// Plugin that ignores input and returns a fixed RenderDescriptor::Rect.
/// The descriptor bytes are embedded in the guest data segment at 1024;
/// `render` copies them over the input buffer (at 2048) and returns their
/// length, so the host reads them back from the same pointer.
fn descriptor_plugin() -> WasmPlugin {
    let descriptor = RenderDescriptor::Rect {
        corner_radius: 7,
        fill: Some(Color::rgba(10, 20, 30, 255)),
        stroke: None,
    };
    let payload = bincode::serialize(&descriptor).unwrap();
    let escaped = payload
        .iter()
        .map(|byte| format!("\\{byte:02x}"))
        .collect::<String>();
    let wat = format!(
        r#"
        (module
          (memory (export "memory") 2)
          (data (i32.const 1024) "{escaped}")
          (func (export "alloc") (param i32) (result i32)
            i32.const 2048)
          (func (export "render") (param i32 i32) (result i32)
            (memory.copy (i32.const 2048) (i32.const 1024) (i32.const {}))
            i32.const {}))
        "#,
        payload.len() as i32,
        payload.len() as i32,
    );
    WasmPlugin::from_wat("fixed-rect", &wat, vec![KindId::from_u128(1)]).unwrap()
}

/// Build a plugin that exports validate and/or schemas with fixed payloads.
fn plugin_with_abi(id: &str, validate: Option<&str>, schemas: Option<&[u8]>) -> WasmPlugin {
    let mut sections = String::new();
    let mut functions = String::new();
    if let Some(message) = validate {
        let reason = bincode::serialize(&message.to_string()).unwrap();
        let escaped = reason
            .iter()
            .map(|byte| format!("\\{byte:02x}"))
            .collect::<String>();
        sections.push_str(&format!("(data (i32.const 4096) \"{escaped}\")\n"));
        functions.push_str("(func (export \"validate\") (param i32 i32) (result i32)\n");
        functions.push_str(&format!(
            "  (memory.copy (i32.const 2048) (i32.const 4096) (i32.const {}))\n",
            reason.len()
        ));
        functions.push_str(&format!("  i32.const {})\n", reason.len() as i32));
    }
    if let Some(payload) = schemas {
        let escaped = payload
            .iter()
            .map(|byte| format!("\\{byte:02x}"))
            .collect::<String>();
        sections.push_str(&format!("(data (i32.const 8192) \"{escaped}\")\n"));
        functions.push_str("(func (export \"schemas\") (param i32 i32) (result i32)\n");
        functions.push_str(&format!(
            "  (memory.copy (i32.const 2048) (i32.const 8192) (i32.const {}))\n",
            payload.len()
        ));
        functions.push_str(&format!("  i32.const {})\n", payload.len() as i32));
    }
    let wat = format!(
        r#"
        (module
          (memory (export "memory") 2)
          {sections}
          (func (export "alloc") (param i32) (result i32) i32.const 2048)
          {functions}
        )
        "#
    );
    WasmPlugin::from_wat(id, &wat, vec![]).unwrap()
}

fn validation_request() -> (ActorId, Action, ResolvedCommand) {
    (
        ActorId::from_u128(1),
        Action::Write,
        ResolvedCommand::RemoveNode {
            id: NodeId::from_u128(1),
        },
    )
}

#[test]
fn legacy_view_prefix_and_redacted_validation_reach_wasm() {
    let mut view = node_view();
    view.attributes
        .insert("label", pg_model::AttrValue::Str("old field".into()));
    view.content = pg_model::NodeContent::new(99, vec![42; 256]);
    let old = bincode::serialize(&(
        view.id,
        view.kind,
        view.transform,
        view.hidden,
        view.locked,
        &view.attributes,
        &view.components,
    ))
    .unwrap();
    assert!(bincode::serialize(&view).unwrap().starts_with(&old));
    let (actor, action, _) = validation_request();
    let command = |content| ResolvedCommand::SetNodeContent {
        id: view.id,
        expected_version: 4,
        content,
    };
    let redacted = bincode::serialized_size(&ValidationRequest {
        actor,
        action,
        command: command(Default::default()),
    })
    .unwrap();
    let wat = format!(
        r#"(module
        (memory (export "memory") 1)
        (func (export "alloc") (param i32) (result i32) i32.const 2048)
        (data (i32.const 1024) "\04\00\00\00\00\00\00\00deny")
        (func (export "validate") (param i32 i32) (result i32)
          (if (i32.ne (local.get 1) (i32.const {redacted})) (then (return (i32.const 0))))
          (memory.copy (local.get 0) (i32.const 1024) (i32.const 12))
          i32.const 12))"#
    );
    let guest = WasmPlugin::from_wat("observer", &wat, vec![view.kind]).unwrap();
    let mut registry = PluginRegistry::new();
    registry.register(Box::new(guest));
    assert_eq!(
        registry
            .validate(actor, action, &command(view.content))
            .unwrap_err()
            .reason,
        "deny"
    );
}

#[test]
fn wasm_plugin_validate_rejects_with_reason() {
    let plugin = plugin_with_abi("rejector", Some("blocked by wasm policy"), None);
    let (actor, action, command) = validation_request();
    let error = plugin.validate(actor, action, &command).unwrap_err();
    assert_eq!(error.reason, "blocked by wasm policy");
}

#[test]
fn wasm_plugin_validate_allows_when_export_returns_zero() {
    // No validate export at all -> call_guest fails -> host allows (fail-open),
    // matching native plugins that do not override validate.
    let plugin = descriptor_plugin();
    let (actor, action, command) = validation_request();
    assert!(plugin.validate(actor, action, &command).is_ok());
}

#[test]
fn wasm_plugin_declares_component_schemas() {
    use pg_model::{ComponentId, FieldDef, FieldType};
    let schemas = vec![ComponentSchema {
        id: ComponentId::from_u128(3),
        kind: KindId::from_u128(1),
        version: 1,
        fields: vec![FieldDef {
            name: "label".into(),
            field_type: FieldType::Str,
            required: true,
        }],
    }];
    let payload = bincode::serialize(&schemas).unwrap();
    let plugin = plugin_with_abi("schema-provider", None, Some(&payload));
    let declared = plugin.component_schemas();
    assert_eq!(declared, schemas);
}

#[test]
fn wasm_plugin_returns_declarative_descriptor() {
    let plugin = descriptor_plugin();
    let descriptor = plugin.render(&node_view()).unwrap();
    assert!(matches!(
        descriptor,
        RenderDescriptor::Rect {
            corner_radius: 7,
            ..
        }
    ));
}

#[test]
fn wasm_plugin_works_through_plugin_registry() {
    let mut registry = PluginRegistry::new();
    registry.register(Box::new(descriptor_plugin()));
    let descriptor = registry.render(&node_view()).unwrap();
    assert!(matches!(
        descriptor,
        RenderDescriptor::Rect {
            corner_radius: 7,
            ..
        }
    ));
}

#[test]
fn trapping_plugin_returns_none_without_panicking() {
    let plugin = WasmPlugin::from_wat(
        "trap",
        r#"
        (module
          (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32) i32.const 64)
          (func (export "render") (param i32 i32) (result i32) unreachable)
        )
        "#,
        vec![],
    )
    .unwrap();
    assert!(plugin.render(&node_view()).is_none());
}

#[test]
fn invalid_module_is_rejected() {
    assert!(WasmPlugin::from_wasm("bad", b"not wasm", vec![]).is_err());
}

#[test]
fn plugin_id_and_kinds_are_exposed() {
    let plugin = descriptor_plugin();
    assert_eq!(plugin.id(), "fixed-rect");
    assert_eq!(plugin.node_kinds(), vec![KindId::from_u128(1)]);
}

#[test]
fn wasm_validate_trap_fails_closed() {
    let wat = r#"
        (module
          (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32) i32.const 64)
          (func (export "validate") (param i32 i32) (result i32) unreachable)
        )
    "#;
    let plugin = WasmPlugin::from_wat("trap-validator", wat, vec![]).unwrap();
    let (actor, action, command) = validation_request();
    assert_eq!(
        plugin.validate(actor, action, &command).unwrap_err().reason,
        "plugin validation failed"
    );
}

#[test]
fn wasm_tool_call_enforces_network_capability() {
    use pg_model::PluginToolDescriptor;
    let wat = r#"
        (module
          (import "env" "web_search" (func $search (param i32 i32 i32 i32) (result i32)))
          (memory (export "memory") 32)
          (func (export "alloc") (param i32) (result i32) i32.const 2048)
          (func (export "tool_call") (param $ptr i32) (param $len i32) (result i32)
            (local $n i32)
            (local.set $n (call $search (local.get $ptr) (local.get $len) (i32.const 1048576) (i32.const 524288)))
            (if (i32.gt_s (local.get $n) (i32.const 0))
              (then (memory.copy (local.get $ptr) (i32.const 1048576) (local.get $n))))
            (local.get $n)))
    "#;
    let descriptor = PluginToolDescriptor {
        plugin_id: "plugin.web-search".into(),
        id: "plugin.web-search.search".into(),
        label: "Web search".into(),
        description: "Search the web".into(),
        parameters: serde_json::json!({"type": "object"}),
        risk: "network".into(),
        ..Default::default()
    };
    let plugin =
        WasmPlugin::from_wat_with_tools("plugin.web-search", wat, vec![], vec![descriptor], false)
            .unwrap();
    assert_eq!(plugin.plugin_tools().len(), 1);
    let error = plugin
        .call_plugin_tool(
            "plugin.web-search.search",
            &serde_json::json!({"query": "rust"}),
        )
        .unwrap_err();
    assert!(error.reason.contains("network capability"));
    assert!(
        plugin
            .call_plugin_tool("plugin.web-search.missing", &serde_json::json!({}))
            .unwrap_err()
            .reason
            .contains("unknown plugin tool")
    );
}

#[test]
fn compiles_wat_or_wasm_bytes() {
    let wasm = compile_wasm_or_wat("demo", b"(module (memory (export \"memory\") 1))").unwrap();
    assert!(wasm.starts_with(b"\0asm"));
    let same = compile_wasm_or_wat("demo", &wasm).unwrap();
    assert_eq!(wasm, same);
    assert!(compile_wasm_or_wat("demo", b"not wasm").is_err());
}
