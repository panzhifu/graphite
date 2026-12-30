//! Host-side plugin contract.
//!
//! A plugin defines semantics only. It never owns document data, never paints
//! pixels, and never re-parses historical intents. Everything crossing this
//! boundary is a schema, a command, or a declarative descriptor. A future
//! WASM adapter can implement `Plugin` by marshalling these plain values
//! across the guest boundary.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Action, ActorId, Attributes, ComponentSchema, KindId, NodeId, NodeOperationDescriptor,
    NodeOperationRegistry, NodeTypeDescriptor, ResolvedCommand, Transform2D,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub color: Color,
    pub width: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RenderDescriptor {
    Rect {
        corner_radius: i32,
        fill: Option<Color>,
        stroke: Option<Stroke>,
    },
    Ellipse {
        fill: Option<Color>,
        stroke: Option<Stroke>,
    },
    Text {
        body: String,
        size: i32,
        color: Color,
    },
    Image {
        /// SHA-256 hex hash of the stored asset bytes (`AssetStore` key).
        asset_hash: String,
        /// MIME type used to select the decoder, e.g. `image/png`.
        mime: String,
    },
    Group {
        child_ids: Vec<NodeId>,
    },
    Hidden,
    /// A video resource. Playback is host-provided; the descriptor carries
    /// only content-addressed references and an optional poster frame.
    Video {
        asset_hash: String,
        mime: String,
        #[serde(default)]
        poster_hash: String,
    },
    /// An audio resource. Playback is host-provided.
    Audio {
        asset_hash: String,
        mime: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDescriptor {
    pub name: String,
    pub handles: Vec<String>,
}

/// Agent-visible plugin tool descriptor.
///
/// Plugins can override `Plugin::agent_tools` to expose custom tools. The
/// default implementation derives one tool from every declared node operation,
/// so existing operation plugins become Agent-callable without extra code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentToolDescriptor {
    pub plugin_id: String,
    pub id: String,
    pub label: String,
    pub description: String,
    pub parameters: Value,
    pub kind: Option<KindId>,
    pub operation: String,
    /// Stable risk id consumed by `pg-agent-core`: `read`, `write`, `network`, `shell`.
    #[serde(default = "default_agent_tool_risk")]
    pub risk: String,
}

fn default_agent_tool_risk() -> String {
    "write".into()
}

/// Agent-visible standalone plugin tool, not tied to a canvas node operation.
///
/// The plugin executes it through [`Plugin::call_plugin_tool`]. IDs are stable
/// dotted names beginning with `plugin.` and owned by the declaring plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginToolDescriptor {
    pub plugin_id: String,
    pub id: String,
    pub label: String,
    pub description: String,
    pub parameters: Value,
    /// Stable risk id consumed by `pg-agent-core`: `read`, `write`, `network`, `shell`.
    #[serde(default = "default_agent_tool_risk")]
    pub risk: String,
    /// `direct` or `deferred`. Plugin tools default to `deferred` so they are
    /// discovered through the unified `tool_search`.
    #[serde(default = "default_plugin_exposure")]
    pub exposure: String,
    #[serde(default = "default_plugin_category")]
    pub category: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub guidance: Option<String>,
    #[serde(default = "default_plugin_concurrency")]
    pub concurrency: String,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

fn default_plugin_exposure() -> String {
    "deferred".into()
}

fn default_plugin_category() -> String {
    "plugin".into()
}

fn default_plugin_concurrency() -> String {
    "sequential".into()
}

impl Default for PluginToolDescriptor {
    fn default() -> Self {
        Self {
            plugin_id: String::new(),
            id: String::new(),
            label: String::new(),
            description: String::new(),
            parameters: serde_json::json!({"type": "object"}),
            risk: default_agent_tool_risk(),
            exposure: default_plugin_exposure(),
            category: default_plugin_category(),
            keywords: Vec::new(),
            guidance: None,
            concurrency: default_plugin_concurrency(),
            timeout_ms: None,
        }
    }
}

/// Metadata for one host-rendered panel contributed by a plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginPanelDescriptor {
    pub plugin_id: String,
    /// Stable dotted id: `plugin.<plugin-id>.panel.<local-id>`.
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
}

/// Input for one plugin panel request (initial load or an action).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelRequest {
    pub panel: String,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub payload: Option<String>,
}

/// Declarative panel content rendered by the host UI.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PanelDescriptor {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub blocks: Vec<PanelBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelKeyValue {
    pub key: String,
    pub value: String,
}

/// One declarative block in a plugin panel. The host owns all rendering;
/// buttons send an action back through [`Plugin::call_panel`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PanelBlock {
    Heading {
        text: String,
    },
    Text {
        text: String,
    },
    List {
        items: Vec<String>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    KeyValue {
        items: Vec<PanelKeyValue>,
    },
    Divider,
    Button {
        id: String,
        label: String,
        #[serde(default)]
        payload: Option<String>,
    },
}

/// Read-only projection of a node handed to plugins. It intentionally omits
/// parent links, revisions and version counters: those are host concerns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeView {
    pub id: NodeId,
    pub kind: KindId,
    pub transform: Transform2D,
    pub hidden: bool,
    pub locked: bool,
    pub attributes: Attributes,
    pub components: Vec<(ComponentSchema, Attributes)>,
    #[serde(default)]
    pub content: crate::NodeContent,
    #[serde(default)]
    pub tags: Vec<crate::NodeTag>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationError {
    pub reason: String,
}

/// Implemented by native or WASM-backed plugins.
pub trait Plugin: Send + Sync {
    fn id(&self) -> &str;

    fn node_kinds(&self) -> Vec<KindId>;

    /// Node types contributed by this plugin. Plugins can return descriptors
    /// here directly or implement `node_type` per kind; both are indexed.
    fn node_types(&self) -> Vec<NodeTypeDescriptor> {
        Vec::new()
    }

    /// Metadata for the node types contributed by this plugin.
    fn node_type(&self, _kind: KindId) -> Option<NodeTypeDescriptor> {
        None
    }

    /// Operations the host may expose for this plugin's node kinds.
    fn operations(&self) -> Vec<NodeOperationDescriptor> {
        Vec::new()
    }

    /// Plugin-side validation of a custom operation. The host still applies
    /// the command; this hook only provides plugin semantics / confirmation.
    fn invoke(
        &self,
        _kind: KindId,
        _operation: &str,
        _payload: &serde_json::Value,
        _view: &NodeView,
    ) -> Option<serde_json::Value> {
        None
    }

    fn component_schemas(&self) -> Vec<ComponentSchema>;

    /// Return `Err` to reject a resolved command before it reaches the engine.
    fn validate(
        &self,
        _actor: ActorId,
        _action: Action,
        _command: &ResolvedCommand,
    ) -> Result<(), ValidationError> {
        Ok(())
    }

    /// Produce a declarative description of how a node should be drawn.
    fn render(&self, _view: &NodeView) -> Option<RenderDescriptor> {
        None
    }

    fn tool(&self, _kind: KindId) -> Option<ToolDescriptor> {
        None
    }

    /// Standalone callable tools exposed to Agents, independent of canvas
    /// nodes. Hosts route each call back through [`Plugin::call_plugin_tool`].
    fn plugin_tools(&self) -> Vec<PluginToolDescriptor> {
        Vec::new()
    }

    /// Execute one standalone tool declared by [`Plugin::plugin_tools`].
    fn call_plugin_tool(&self, tool: &str, _arguments: &Value) -> Result<Value, ValidationError> {
        Err(ValidationError {
            reason: format!("plugin tool {tool} is not executable"),
        })
    }

    /// Host-rendered panels declared by this plugin.
    fn plugin_panels(&self) -> Vec<PluginPanelDescriptor> {
        Vec::new()
    }

    /// Load or handle an action for one declared panel.
    fn call_panel(
        &self,
        panel: &str,
        _request: &PanelRequest,
    ) -> Result<PanelDescriptor, ValidationError> {
        Err(ValidationError {
            reason: format!("plugin panel {panel} is not executable"),
        })
    }

    /// Tools exposed to the Agent. Defaults to one tool per declared node
    /// operation, using stable IDs of the form `plugin.<plugin_id>.<operation>`.
    fn agent_tools(&self) -> Vec<AgentToolDescriptor> {
        let plugin_id = self.id().to_string();
        self.operations()
            .into_iter()
            .map(|operation| {
                let id = format!("plugin.{}.{}", plugin_id, operation.id);
                let parameters = serde_json::json!({
                    "type": "object",
                    "properties": {
                        "id": {"type": "string", "description": "node uuid"},
                        "payload": operation.parameters
                    },
                    "required": ["id"]
                });
                AgentToolDescriptor {
                    plugin_id: plugin_id.clone(),
                    id,
                    label: operation.label.clone(),
                    description: operation.label,
                    parameters,
                    kind: operation.kind,
                    operation: operation.id,
                    risk: default_agent_tool_risk(),
                }
            })
            .collect()
    }
}

#[derive(Default)]
pub struct PluginRegistry {
    plugins: Vec<Box<dyn Plugin>>,
    operations: NodeOperationRegistry,
    content_access: std::collections::BTreeMap<usize, Vec<KindId>>,
    plugin_tools: Vec<PluginToolDescriptor>,
    tool_owners: std::collections::BTreeMap<String, usize>,
    plugin_panels: Vec<PluginPanelDescriptor>,
    panel_owners: std::collections::BTreeMap<String, usize>,
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, plugin: Box<dyn Plugin>) {
        if let Err(error) = self.install(plugin, false) {
            log::warn!("{}", error.reason);
        }
    }

    /// Only the host can grant a particular instance access to these view kinds.
    pub fn register_with_content(
        &mut self,
        plugin: Box<dyn Plugin>,
        kinds: &[KindId],
    ) -> Result<(), ValidationError> {
        let index = self.plugins.len();
        self.install(plugin, true)?;
        self.content_access.insert(index, kinds.to_vec());
        Ok(())
    }

    /// Use for new registrations. Legacy register permits a descriptor overlay
    /// for built-in kinds, as required by existing editor plugins.
    pub fn register_unique(&mut self, plugin: Box<dyn Plugin>) -> Result<(), ValidationError> {
        self.install(plugin, true)
    }

    fn install(&mut self, plugin: Box<dyn Plugin>, strict: bool) -> Result<(), ValidationError> {
        if self
            .plugins
            .iter()
            .any(|existing| existing.id() == plugin.id())
        {
            return Err(ValidationError {
                reason: "duplicate plugin id".into(),
            });
        }
        let mut operations = self.operations.clone();
        let mut descriptors = plugin.node_types();
        let kinds = plugin.node_kinds();
        if strict {
            let existing = self.kinds();
            if kinds
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != kinds.len()
                || kinds
                    .iter()
                    .copied()
                    .chain(descriptors.iter().map(|d| d.kind))
                    .any(|kind| existing.contains(&kind) || self.node_type(kind).is_some())
            {
                return Err(ValidationError {
                    reason: "duplicate node kind".into(),
                });
            }
        }
        for kind in kinds {
            let Some(descriptor) = plugin.node_type(kind) else {
                continue;
            };
            if strict && descriptor.kind != kind {
                return Err(ValidationError {
                    reason: "inconsistent node kind".into(),
                });
            }
            if let Some(existing) = descriptors.iter_mut().find(|d| d.kind == kind) {
                *existing = descriptor;
            } else {
                descriptors.push(descriptor);
            }
        }
        for descriptor in descriptors {
            let descriptor = self.complete_descriptor(plugin.id(), descriptor);
            if strict {
                operations.register_type_unique(descriptor)?;
            } else {
                operations.replace_type(descriptor);
            }
        }
        for operation in plugin.operations() {
            operations.register_operation_unique(operation)?;
        }
        let plugin_id = plugin.id().to_string();
        let tools = plugin.plugin_tools();
        let mut tool_owners = self.tool_owners.clone();
        for tool in &tools {
            validate_plugin_tool(&plugin_id, tool)?;
            if tool_owners.contains_key(&tool.id) {
                return Err(ValidationError {
                    reason: "duplicate plugin tool".into(),
                });
            }
            tool_owners.insert(tool.id.clone(), self.plugins.len());
        }
        let panels = plugin.plugin_panels();
        let mut panel_owners = self.panel_owners.clone();
        for panel in &panels {
            validate_plugin_panel(&plugin_id, panel)?;
            if panel_owners.contains_key(&panel.id) {
                return Err(ValidationError {
                    reason: "duplicate plugin panel".into(),
                });
            }
            panel_owners.insert(panel.id.clone(), self.plugins.len());
        }
        self.operations = operations;
        self.tool_owners = tool_owners;
        self.plugin_tools.extend(tools);
        self.panel_owners = panel_owners;
        self.plugin_panels.extend(panels);
        self.plugins.push(plugin);
        Ok(())
    }

    /// Standalone tools declared by all registered plugins.
    pub fn plugin_tools(&self) -> &[PluginToolDescriptor] {
        &self.plugin_tools
    }

    pub fn plugin_tool(&self, id: &str) -> Option<&PluginToolDescriptor> {
        self.plugin_tools.iter().find(|tool| tool.id == id)
    }

    /// Route a standalone plugin tool call to its owning plugin.
    pub fn call_plugin_tool(
        &self,
        tool_id: &str,
        arguments: &Value,
    ) -> Option<Result<Value, ValidationError>> {
        let index = *self.tool_owners.get(tool_id)?;
        let plugin = self.plugins.get(index)?;
        Some(plugin.call_plugin_tool(tool_id, arguments))
    }

    /// Panels declared by all registered plugins.
    pub fn plugin_panels(&self) -> &[PluginPanelDescriptor] {
        &self.plugin_panels
    }

    pub fn plugin_panel(&self, id: &str) -> Option<&PluginPanelDescriptor> {
        self.plugin_panels.iter().find(|panel| panel.id == id)
    }

    /// Route a panel request to its owning plugin.
    pub fn call_panel(
        &self,
        panel_id: &str,
        request: &PanelRequest,
    ) -> Option<Result<PanelDescriptor, ValidationError>> {
        let index = *self.panel_owners.get(panel_id)?;
        let plugin = self.plugins.get(index)?;
        Some(plugin.call_panel(panel_id, request))
    }

    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// Stable IDs of the registered plugins, in registration order.
    pub fn plugin_ids(&self) -> Vec<&str> {
        self.plugins.iter().map(|plugin| plugin.id()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    pub fn validate(
        &self,
        actor: ActorId,
        action: Action,
        command: &ResolvedCommand,
    ) -> Result<(), ValidationError> {
        let redacted;
        let command = match command {
            ResolvedCommand::SetNodeContent {
                id,
                expected_version,
                ..
            } => {
                redacted = ResolvedCommand::SetNodeContent {
                    id: *id,
                    expected_version: *expected_version,
                    content: Default::default(),
                };
                &redacted
            }
            ResolvedCommand::UndoTransaction { .. } | ResolvedCommand::RedoTransaction { .. } => {
                return Err(ValidationError {
                    reason: "history markers require the history API".into(),
                });
            }
            _ => command,
        };
        for plugin in &self.plugins {
            plugin.validate(actor, action, command)?;
        }
        Ok(())
    }

    pub(crate) fn view_content(&self, node: &crate::Node) -> crate::NodeContent {
        if self
            .content_access
            .values()
            .any(|kinds| kinds.contains(&node.kind))
        {
            node.content.clone()
        } else {
            crate::NodeContent::default()
        }
    }

    pub fn render(&self, view: &NodeView) -> Option<RenderDescriptor> {
        self.with_view(view, |plugin, visible| plugin.render(visible))
    }

    fn with_view<T>(
        &self,
        view: &NodeView,
        mut call: impl FnMut(&dyn Plugin, &NodeView) -> Option<T>,
    ) -> Option<T> {
        let mut redacted = None;
        self.plugins.iter().enumerate().find_map(|(index, plugin)| {
            let visible = if view.content == crate::NodeContent::default()
                || self
                    .content_access
                    .get(&index)
                    .is_some_and(|kinds| kinds.contains(&view.kind))
            {
                view
            } else {
                redacted.get_or_insert_with(|| NodeView {
                    id: view.id,
                    kind: view.kind,
                    transform: view.transform,
                    hidden: view.hidden,
                    locked: view.locked,
                    attributes: view.attributes.clone(),
                    components: view.components.clone(),
                    content: Default::default(),
                    tags: view.tags.clone(),
                })
            };
            call(plugin.as_ref(), visible)
        })
    }

    pub fn tool(&self, kind: KindId) -> Option<ToolDescriptor> {
        self.plugins.iter().find_map(|plugin| plugin.tool(kind))
    }

    /// Agent-visible tools declared by all registered plugins.
    pub fn agent_tools(&self) -> Vec<AgentToolDescriptor> {
        self.plugins
            .iter()
            .flat_map(|plugin| plugin.agent_tools())
            .collect()
    }

    pub fn component_schemas(&self) -> Vec<ComponentSchema> {
        self.plugins
            .iter()
            .flat_map(|plugin| plugin.component_schemas())
            .collect()
    }

    pub fn recognizes_kind(&self, kind: KindId) -> bool {
        self.node_type(kind).is_some()
            || self
                .plugins
                .iter()
                .any(|plugin| plugin.node_kinds().contains(&kind))
    }

    pub fn kinds(&self) -> Vec<KindId> {
        self.plugins
            .iter()
            .flat_map(|plugin| plugin.node_kinds())
            .collect()
    }

    pub fn node_type(&self, kind: KindId) -> Option<&NodeTypeDescriptor> {
        self.operations.node_type(kind)
    }

    /// Fill in UI metadata that a plugin left at its declarative default.
    fn complete_descriptor(
        &self,
        plugin_id: &str,
        mut descriptor: NodeTypeDescriptor,
    ) -> NodeTypeDescriptor {
        if descriptor.display_name.is_empty() {
            descriptor.display_name = plugin_id.to_owned();
        }
        if descriptor.default_size.0 <= 0. || descriptor.default_size.1 <= 0. {
            descriptor.default_size = (160., 100.);
        }
        descriptor
    }

    /// Node type descriptors contributed by all registered plugins.
    pub fn node_types(&self) -> impl Iterator<Item = &NodeTypeDescriptor> {
        self.operations.node_types()
    }

    pub fn operations_for(&self, kind: KindId) -> Vec<NodeOperationDescriptor> {
        self.operations.operations_for(kind)
    }

    pub fn invoke(
        &self,
        kind: KindId,
        operation: &str,
        payload: &serde_json::Value,
        view: &NodeView,
    ) -> Option<serde_json::Value> {
        self.with_view(view, |plugin, visible| {
            plugin.invoke(kind, operation, payload, visible)
        })
    }
}

fn validate_plugin_panel(
    plugin_id: &str,
    panel: &PluginPanelDescriptor,
) -> Result<(), ValidationError> {
    if panel.plugin_id != plugin_id {
        return Err(ValidationError {
            reason: "plugin panel owner mismatch".into(),
        });
    }
    let valid_id = panel.id.starts_with("plugin.")
        && panel.id.len() <= 128
        && panel.id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
        && !panel.id.contains("..")
        && panel
            .id
            .strip_prefix("plugin.")
            .is_some_and(|rest| !rest.is_empty());
    if !valid_id {
        return Err(ValidationError {
            reason: "invalid plugin panel id".into(),
        });
    }
    Ok(())
}

fn validate_plugin_tool(
    plugin_id: &str,
    tool: &PluginToolDescriptor,
) -> Result<(), ValidationError> {
    if tool.plugin_id != plugin_id {
        return Err(ValidationError {
            reason: "plugin tool owner mismatch".into(),
        });
    }
    let valid_id = tool.id.starts_with("plugin.")
        && tool.id.len() <= 128
        && tool.id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
        && !tool.id.contains("..")
        && tool
            .id
            .strip_prefix("plugin.")
            .is_some_and(|rest| !rest.is_empty());
    if !valid_id {
        return Err(ValidationError {
            reason: "invalid plugin tool id".into(),
        });
    }
    if !tool.parameters.is_object() {
        return Err(ValidationError {
            reason: "plugin tool parameters must be a JSON object".into(),
        });
    }
    if !matches!(tool.risk.as_str(), "read" | "write" | "network" | "shell") {
        return Err(ValidationError {
            reason: "invalid plugin tool risk".into(),
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
