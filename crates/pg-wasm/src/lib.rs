//! WASM plugin runtime backed by `wasmi`.
//!
//! Plugins define semantics only: they receive read-only data and return
//! declarative results. They never touch document data, never paint pixels,
//! and never parse historical intents.
//!
//! Each call instantiates a fresh, isolated store from the module bytes, so a
//! trap or state mutation in one call cannot affect another call. This is why
//! `WasmPlugin` is `Send + Sync` even though `wasmi::Store` is not.

use std::collections::BTreeSet;

use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{
    Action, ActorId, ComponentSchema, KindId, NodeView, PanelDescriptor, PanelRequest, Plugin,
    PluginPanelDescriptor, PluginToolDescriptor, RenderDescriptor, ResolvedCommand,
    ValidationError,
};
use serde::{Deserialize, Serialize};
use wasmi::{Caller, Engine, Extern, Linker, Module, Store};

mod network;
pub use network::{PluginToolCallRequest, parse_bing_results};

/// Input to the guest `validate` function (bincode encoded).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationRequest {
    pub actor: ActorId,
    pub action: Action,
    pub command: ResolvedCommand,
}

/// Compile a WASM binary or WAT text module, rejecting invalid input.
pub fn compile_wasm_or_wat(id: &str, bytes: &[u8]) -> AppResult<Vec<u8>> {
    if bytes.starts_with(b"\0asm") {
        return Ok(bytes.to_vec());
    }
    let text = std::str::from_utf8(bytes).map_err(|error| {
        AppError::new(
            ErrorCode::PluginLoadFailed,
            "plugin module is not WASM or UTF-8 WAT",
        )
        .with_source(error)
        .with_field("plugin", id)
    })?;
    wat::parse_str(text).map_err(|error| {
        AppError::new(ErrorCode::PluginLoadFailed, "invalid WAT plugin module")
            .with_source(error)
            .with_field("plugin", id)
    })
}

/// Guest ABI (all buffers are bincode encoded unless noted):
/// - `memory` (exported)
/// - `alloc(size: i32) -> ptr: i32`
/// - `render(ptr: i32, len: i32) -> out_len: i32` (0 = no descriptor)
/// - `validate(ptr: i32, len: i32) -> out_len: i32` (0 = allowed, else a
///   bincode-encoded `String` error message follows at `ptr`)
/// - `schemas(ptr: i32, len: i32) -> out_len: i32` (bincode `Vec<ComponentSchema>`;
///   absent export means no schemas)
/// - `tool_call(ptr: i32, len: i32) -> out_len: i32` (bincode
///   `PluginToolCallRequest`; writes UTF-8 JSON result at `ptr`)
/// - `panel(ptr: i32, len: i32) -> out_len: i32` (bincode `PanelRequest`;
///   writes UTF-8 JSON `PanelDescriptor` at `ptr`; required when manifest
///   declares panels)
///
/// Host imports:
/// - `env.web_search(req_ptr, req_len, out_ptr, out_cap) -> out_len` (network
///   capability required; absent capability returns a JSON error object)
pub struct WasmPlugin {
    id: String,
    module_bytes: Vec<u8>,
    kinds: Vec<KindId>,
    tools: Vec<PluginToolDescriptor>,
    panels: Vec<PluginPanelDescriptor>,
    network: bool,
    exports: BTreeSet<String>,
}

impl WasmPlugin {
    pub fn from_wasm(id: impl Into<String>, wasm: &[u8], kinds: Vec<KindId>) -> AppResult<Self> {
        Self::from_wasm_with_tools(id, wasm, kinds, Vec::new(), false)
    }

    pub fn from_wasm_with_tools(
        id: impl Into<String>,
        wasm: &[u8],
        kinds: Vec<KindId>,
        tools: Vec<PluginToolDescriptor>,
        network: bool,
    ) -> AppResult<Self> {
        Self::from_wasm_with_tools_and_panels(id, wasm, kinds, tools, Vec::new(), network)
    }

    pub fn from_wasm_with_tools_and_panels(
        id: impl Into<String>,
        wasm: &[u8],
        kinds: Vec<KindId>,
        tools: Vec<PluginToolDescriptor>,
        panels: Vec<PluginPanelDescriptor>,
        network: bool,
    ) -> AppResult<Self> {
        let id = id.into();
        let module_bytes = compile_wasm_or_wat(&id, wasm)?;
        let engine = Engine::default();
        let module = Module::new(&engine, &module_bytes).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "invalid wasm plugin module")
                .with_source(error)
                .with_field("plugin", &id)
        })?;
        let exports: BTreeSet<String> = module
            .exports()
            .map(|export| export.name().to_owned())
            .collect();
        if !panels.is_empty() && !exports.contains("panel") {
            return Err(AppError::new(
                ErrorCode::PluginLoadFailed,
                "plugin declares panels but the module does not export panel(ptr,len)->i32",
            )
            .with_field("plugin", id));
        }
        Ok(Self {
            id,
            module_bytes,
            kinds,
            tools,
            panels,
            network,
            exports,
        })
    }

    pub fn from_wat(id: impl Into<String>, wat: &str, kinds: Vec<KindId>) -> AppResult<Self> {
        let id = id.into();
        let wasm = wat::parse_str(wat).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "invalid wasm plugin text")
                .with_source(error)
                .with_field("plugin", &id)
        })?;
        Self::from_wasm_with_tools(id, &wasm, kinds, Vec::new(), false)
    }

    pub fn from_wat_with_tools(
        id: impl Into<String>,
        wat: &str,
        kinds: Vec<KindId>,
        tools: Vec<PluginToolDescriptor>,
        network: bool,
    ) -> AppResult<Self> {
        let id = id.into();
        let wasm = wat::parse_str(wat).map_err(|error| {
            AppError::new(ErrorCode::PluginLoadFailed, "invalid wasm plugin text")
                .with_source(error)
                .with_field("plugin", &id)
        })?;
        Self::from_wasm_with_tools(id, &wasm, kinds, tools, network)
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
        let mut linker = Linker::new(&engine);
        let network = self.network;
        linker
            .func_wrap(
                "env",
                "web_search",
                move |mut caller: Caller<'_, ()>,
                      req_ptr: i32,
                      req_len: i32,
                      out_ptr: i32,
                      out_cap: i32|
                      -> i32 {
                    let Some(memory) = caller.get_export("memory").and_then(Extern::into_memory)
                    else {
                        return -1;
                    };
                    let Ok(start) = usize::try_from(req_ptr) else {
                        return -1;
                    };
                    let Ok(len) = usize::try_from(req_len) else {
                        return -1;
                    };
                    let Some(end) = start.checked_add(len) else {
                        return -1;
                    };
                    let Some(request) = memory.data(&caller).get(start..end) else {
                        return -1;
                    };
                    let response = network::web_search_response(request, network);
                    let Ok(cap) = usize::try_from(out_cap) else {
                        return -1;
                    };
                    let Ok(target) = usize::try_from(out_ptr) else {
                        return -1;
                    };
                    if response.len() > cap {
                        return -1;
                    }
                    let Some(out_end) = target.checked_add(response.len()) else {
                        return -1;
                    };
                    let Some(destination) = memory.data_mut(&mut caller).get_mut(target..out_end)
                    else {
                        return -1;
                    };
                    destination.copy_from_slice(&response);
                    i32::try_from(response.len()).unwrap_or(-1)
                },
            )
            .map_err(|error| {
                plugin_error("failed to register host imports".into()).with_source(error)
            })?;
        let instance = linker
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
            .get_memory(&store, "memory")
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
        // Absent export means this plugin has no validation hook. Once an
        // export exists, any trap/encoding error fails closed.
        if !self.exports.contains("validate") {
            return Ok(());
        }
        let request = ValidationRequest {
            actor,
            action,
            command: command.clone(),
        };
        let input = match bincode::serialize(&request) {
            Ok(input) => input,
            Err(error) => {
                log::error!(target: "pg_wasm", "plugin '{}' failed to encode validation request: {}", self.id, error);
                return Err(ValidationError {
                    reason: "plugin validation failed".into(),
                });
            }
        };
        let output = match self.call_guest("validate", &input) {
            Ok(output) => output,
            Err(error) => {
                log::error!(target: "pg_wasm", "plugin '{}' validate call failed: {}", self.id, error);
                return Err(ValidationError {
                    reason: "plugin validation failed".into(),
                });
            }
        };
        match output {
            None => Ok(()), // 0 = allowed
            Some(bytes) => match bincode::deserialize::<String>(&bytes) {
                Ok(reason) => Err(ValidationError { reason }),
                Err(error) => {
                    log::error!(target: "pg_wasm", "plugin '{}' returned malformed validation error: {}", self.id, error);
                    Err(ValidationError {
                        reason: "plugin validation failed".into(),
                    })
                }
            },
        }
    }

    fn plugin_tools(&self) -> Vec<PluginToolDescriptor> {
        self.tools.clone()
    }

    fn call_plugin_tool(
        &self,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, ValidationError> {
        if !self.tools.iter().any(|descriptor| descriptor.id == tool) {
            return Err(ValidationError {
                reason: format!("unknown plugin tool {tool}"),
            });
        }
        if !self.exports.contains("tool_call") {
            return Err(ValidationError {
                reason: format!("plugin {} does not export tool_call", self.id),
            });
        }
        let request = PluginToolCallRequest {
            tool: tool.to_owned(),
            arguments: serde_json::to_string(arguments).map_err(|error| ValidationError {
                reason: format!("cannot encode tool arguments: {error}"),
            })?,
        };
        let input = bincode::serialize(&request).map_err(|error| ValidationError {
            reason: format!("cannot encode tool request: {error}"),
        })?;
        let output = match self.call_guest("tool_call", &input) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                return Err(ValidationError {
                    reason: format!("plugin {tool} returned no result"),
                });
            }
            Err(error) => {
                log::error!(target: "pg_wasm", "plugin '{}' tool '{}' failed: {}", self.id, tool, error);
                return Err(ValidationError {
                    reason: format!("plugin {tool} failed"),
                });
            }
        };
        let value: serde_json::Value =
            serde_json::from_slice(&output).map_err(|error| ValidationError {
                reason: format!("plugin {tool} returned invalid JSON: {error}"),
            })?;
        if let Some(object) = value.as_object()
            && object.len() == 1
            && let Some(message) = object.get("error").and_then(serde_json::Value::as_str)
        {
            return Err(ValidationError {
                reason: message.to_owned(),
            });
        }
        Ok(value)
    }

    fn plugin_panels(&self) -> Vec<PluginPanelDescriptor> {
        self.panels.clone()
    }

    fn call_panel(
        &self,
        panel: &str,
        request: &PanelRequest,
    ) -> Result<PanelDescriptor, ValidationError> {
        if !self.panels.iter().any(|item| item.id == panel) {
            return Err(ValidationError {
                reason: format!("unknown plugin panel {panel}"),
            });
        }
        if !self.exports.contains("panel") {
            return Err(ValidationError {
                reason: format!("plugin {} does not export panel", self.id),
            });
        }
        let input = bincode::serialize(request).map_err(|error| ValidationError {
            reason: format!("cannot encode panel request: {error}"),
        })?;
        let output = match self.call_guest("panel", &input) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                return Err(ValidationError {
                    reason: format!("plugin panel {panel} returned no result"),
                });
            }
            Err(error) => {
                log::error!(target: "pg_wasm", "plugin '{}' panel '{}' failed: {}", self.id, panel, error);
                return Err(ValidationError {
                    reason: format!("plugin panel {panel} failed"),
                });
            }
        };
        serde_json::from_slice::<PanelDescriptor>(&output).map_err(|error| ValidationError {
            reason: format!("plugin panel {panel} returned invalid JSON: {error}"),
        })
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
