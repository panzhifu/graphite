//! WASM plugin runtime backed by `wasmi`.
//!
//! Plugins define semantics only: they receive read-only data and return
//! declarative results. They never touch document data, never paint pixels,
//! and never parse historical intents.
//!
//! Each call instantiates a fresh, isolated store from the module bytes, so a
//! trap or state mutation in one call cannot affect another call. This is why
//! `WasmPlugin` is `Send + Sync` even though `wasmi::Store` is not.

use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{
    Action, ActorId, ComponentSchema, KindId, NodeView, Plugin, RenderDescriptor, ResolvedCommand,
    ValidationError,
};
use serde::{Deserialize, Serialize};
use wasmi::{Engine, Linker, Module, Store};

/// Input to the guest `validate` function (bincode encoded).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationRequest {
    pub actor: ActorId,
    pub action: Action,
    pub command: ResolvedCommand,
}

/// Guest ABI (all buffers are bincode encoded unless noted):
/// - `memory` (exported)
/// - `alloc(size: i32) -> ptr: i32`
/// - `render(ptr: i32, len: i32) -> out_len: i32` (0 = no descriptor)
/// - `validate(ptr: i32, len: i32) -> out_len: i32` (0 = allowed, else a
///   bincode-encoded `String` error message follows at `ptr`)
/// - `schemas(ptr: i32, len: i32) -> out_len: i32` (bincode `Vec<ComponentSchema>`;
///   absent export means no schemas)
pub struct WasmPlugin {
    id: String,
    module_bytes: Vec<u8>,
    kinds: Vec<KindId>,
}

impl WasmPlugin {
    pub fn from_wasm(id: impl Into<String>, wasm: &[u8], kinds: Vec<KindId>) -> AppResult<Self> {
        let id = id.into();
        let engine = Engine::default();
        Module::new(&engine, wasm).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "invalid wasm plugin module")
                .with_source(error)
                .with_field("plugin", &id)
        })?;
        Ok(Self {
            id,
            module_bytes: wasm.to_vec(),
            kinds,
        })
    }

    pub fn from_wat(id: impl Into<String>, wat: &str, kinds: Vec<KindId>) -> AppResult<Self> {
        let id = id.into();
        let wasm = wat::parse_str(wat).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "invalid wasm plugin text")
                .with_source(error)
                .with_field("plugin", &id)
        })?;
        Self::from_wasm(id, &wasm, kinds)
    }

    /// Call a guest function with a bincode-encoded input buffer and read back
    /// a bincode-encoded output. Returns `None` when the guest returns 0.
    fn call_guest(&self, func_name: &str, input: &[u8]) -> AppResult<Option<Vec<u8>>> {
        let plugin_error = |message: String| {
            AppError::new(ErrorCode::PluginLoadFailed, message).with_field("plugin", &self.id)
        };
        let engine = Engine::default();
        let module = Module::new(&engine, &self.module_bytes).map_err(|error| {
            plugin_error("invalid wasm plugin module".into()).with_source(error)
        })?;
        let mut store = Store::new(&engine, ());
        let instance = Linker::new(&engine)
            .instantiate_and_start(&mut store, &module)
            .map_err(|error| {
                plugin_error("failed to instantiate wasm plugin".into()).with_source(error)
            })?;

        let alloc = instance
            .get_typed_func::<i32, i32>(&store, "alloc")
            .map_err(|_| plugin_error("plugin does not export alloc(i32)->i32".into()))?;
        let ptr = alloc
            .call(&mut store, input.len() as i32)
            .map_err(|error| plugin_error("plugin alloc trapped".into()).with_source(error))?;

        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| plugin_error("plugin does not export memory".into()))?;
        memory
            .write(&mut store, ptr as usize, input)
            .map_err(|error| {
                plugin_error("plugin memory write failed".into()).with_source(error)
            })?;

        let function = instance
            .get_typed_func::<(i32, i32), i32>(&store, func_name)
            .map_err(|_| {
                plugin_error(format!("plugin does not export {func_name}(i32,i32)->i32"))
            })?;
        let out_len = function
            .call(&mut store, (ptr, input.len() as i32))
            .map_err(|error| {
                log::error!(target: "pg_wasm", "plugin '{}' {} trapped: {}", self.id, func_name, error);
                plugin_error(format!("plugin {func_name} trapped")).with_source(error)
            })?;
        if out_len <= 0 {
            return Ok(None);
        }

        let start = ptr.max(0) as usize;
        let end = start.saturating_add(out_len as usize);
        let bytes = memory
            .data(&store)
            .get(start..end)
            .ok_or_else(|| plugin_error("plugin returned an out-of-bounds length".into()))?;
        Ok(Some(bytes.to_vec()))
    }
}

impl Plugin for WasmPlugin {
    fn id(&self) -> &str {
        &self.id
    }

    fn node_kinds(&self) -> Vec<KindId> {
        self.kinds.clone()
    }

    fn component_schemas(&self) -> Vec<ComponentSchema> {
        // Empty input; guest writes a bincode-encoded Vec<ComponentSchema>.
        // Plugins that don't export `schemas` simply declare none.
        let Ok(Some(bytes)) = self.call_guest("schemas", &[]) else {
            return Vec::new();
        };
        bincode::deserialize(&bytes).unwrap_or_default()
    }

    fn render(&self, view: &NodeView) -> Option<RenderDescriptor> {
        let input = bincode::serialize(view).ok()?;
        let output = self.call_guest("render", &input).ok()??;
        bincode::deserialize(&output).ok()
    }

    fn validate(
        &self,
        actor: ActorId,
        action: Action,
        command: &ResolvedCommand,
    ) -> Result<(), ValidationError> {
        let request = ValidationRequest {
            actor,
            action,
            command: command.clone(),
        };
        let input = match bincode::serialize(&request) {
            Ok(input) => input,
            Err(error) => {
                log::error!(target: "pg_wasm", "plugin '{}' failed to encode validation request: {}", self.id, error);
                return Ok(());
            }
        };
        let output = match self.call_guest("validate", &input) {
            Ok(output) => output,
            Err(error) => {
                log::error!(target: "pg_wasm", "plugin '{}' validate call failed: {}", self.id, error);
                return Ok(());
            }
        };
        match output {
            None => Ok(()), // 0 = allowed
            Some(bytes) => match bincode::deserialize::<String>(&bytes) {
                Ok(reason) => Err(ValidationError { reason }),
                Err(error) => {
                    log::error!(target: "pg_wasm", "plugin '{}' returned malformed validation error: {}", self.id, error);
                    Ok(())
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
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
}
