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
        self.operations = operations;
        self.plugins.push(plugin);
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AttrValue, ComponentId, NodeFlags};

    struct ShapePlugin {
        kind: KindId,
        component: ComponentId,
    }

    impl Plugin for ShapePlugin {
        fn id(&self) -> &str {
            "shape"
        }

        fn node_kinds(&self) -> Vec<KindId> {
            vec![self.kind]
        }

        fn component_schemas(&self) -> Vec<ComponentSchema> {
            vec![ComponentSchema {
                id: self.component,
                kind: self.kind,
                version: 1,
                fields: vec![],
            }]
        }

        fn render(&self, view: &NodeView) -> Option<RenderDescriptor> {
            if view.kind != self.kind {
                return None;
            }
            if let Some((_, values)) = view
                .components
                .iter()
                .find(|(schema, _)| schema.id == self.component)
                && let Some(label) = values.get("label").and_then(AttrValue::as_str)
            {
                return Some(RenderDescriptor::Text {
                    body: label.to_string(),
                    size: 14,
                    color: Color::rgba(255, 255, 255, 255),
                });
            }
            Some(RenderDescriptor::Rect {
                corner_radius: 8,
                fill: Some(Color::rgba(40, 80, 120, 255)),
                stroke: None,
            })
        }

        fn tool(&self, kind: KindId) -> Option<ToolDescriptor> {
            (kind == self.kind).then(|| ToolDescriptor {
                name: "move".into(),
                handles: vec!["corner".into()],
            })
        }
    }

    fn view(kind: KindId, components: Vec<(ComponentSchema, Attributes)>) -> NodeView {
        NodeView {
            id: NodeId::from_u128(1),
            kind,
            transform: Transform2D::identity(),
            hidden: false,
            locked: NodeFlags::NONE.bits() != 0,
            attributes: Attributes::new(),
            content: Default::default(),
            components,
            tags: Vec::new(),
        }
    }

    #[test]
    fn media_kinds_preserve_existing_wasm_descriptor_tags() {
        let group = RenderDescriptor::Group {
            child_ids: Vec::new(),
        };
        for (descriptor, tag) in [(group, 4_u32), (RenderDescriptor::Hidden, 5)] {
            assert_eq!(
                &bincode::serialize(&descriptor).unwrap()[..4],
                &tag.to_le_bytes()
            );
        }
    }

    #[test]
    fn plugin_provides_declarative_render_descriptor() {
        let kind = KindId::from_u128(1);
        let component = ComponentId::from_u128(2);
        let mut registry = PluginRegistry::new();
        registry.register(Box::new(ShapePlugin { kind, component }));

        let descriptor = registry.render(&view(kind, vec![])).unwrap();
        assert!(matches!(
            descriptor,
            RenderDescriptor::Rect {
                corner_radius: 8,
                ..
            }
        ));
        assert_eq!(registry.kinds(), vec![kind]);
        assert_eq!(registry.tool(kind).unwrap().name, "move");
    }

    #[test]
    fn plugin_render_descriptor_is_serializable() {
        let descriptor = RenderDescriptor::Text {
            body: "hello".into(),
            size: 14,
            color: Color::rgba(0, 0, 0, 255),
        };
        let bytes = bincode::serialize(&descriptor).unwrap();
        let restored: RenderDescriptor = bincode::deserialize(&bytes).unwrap();
        assert_eq!(descriptor, restored);

        for media in [
            RenderDescriptor::Video {
                asset_hash: "abc".into(),
                mime: "video/mp4".into(),
                poster_hash: "poster".into(),
            },
            RenderDescriptor::Audio {
                asset_hash: "def".into(),
                mime: "audio/mpeg".into(),
            },
        ] {
            let bytes = bincode::serialize(&media).unwrap();
            assert_eq!(
                bincode::deserialize::<RenderDescriptor>(&bytes).unwrap(),
                media
            );
        }
    }

    #[test]
    fn validator_can_reject_command() {
        struct Rejector;
        impl Plugin for Rejector {
            fn id(&self) -> &str {
                "rejector"
            }
            fn node_kinds(&self) -> Vec<KindId> {
                vec![]
            }
            fn component_schemas(&self) -> Vec<ComponentSchema> {
                vec![]
            }
            fn validate(
                &self,
                _actor: ActorId,
                _action: Action,
                _command: &ResolvedCommand,
            ) -> Result<(), ValidationError> {
                Err(ValidationError {
                    reason: "blocked".into(),
                })
            }
        }

        let mut registry = PluginRegistry::new();
        registry.register(Box::new(Rejector));
        let command = ResolvedCommand::RemoveNode {
            id: NodeId::from_u128(1),
        };
        let error = registry
            .validate(ActorId::from_u128(1), Action::Delete, &command)
            .unwrap_err();
        assert_eq!(error.reason, "blocked");
    }

    struct DescriptorPlugin {
        node_types: Vec<NodeTypeDescriptor>,
        per_kind: Vec<NodeTypeDescriptor>,
        kinds: Vec<KindId>,
    }

    impl Plugin for DescriptorPlugin {
        fn id(&self) -> &str {
            "descriptor-plugin"
        }
        fn node_kinds(&self) -> Vec<KindId> {
            self.kinds.clone()
        }
        fn node_types(&self) -> Vec<NodeTypeDescriptor> {
            self.node_types.clone()
        }
        fn node_type(&self, kind: KindId) -> Option<NodeTypeDescriptor> {
            self.per_kind.iter().find(|d| d.kind == kind).cloned()
        }
        fn component_schemas(&self) -> Vec<ComponentSchema> {
            Vec::new()
        }
    }

    fn descriptor(kind: u128, display_name: &str, default_size: (f64, f64)) -> NodeTypeDescriptor {
        NodeTypeDescriptor {
            kind: KindId::from_u128(kind),
            display_name: display_name.into(),
            icon: None,
            default_size,
            aliases: vec!["model".into()],
            creatable: true,
            ports: Some(vec![]),
        }
    }

    #[test]
    fn register_indexes_both_descriptor_sources_and_completes_defaults() {
        let from_types = KindId::from_u128(0x1234_5678);
        let from_kind = KindId::from_u128(0x1234_5679);
        let mut registry = PluginRegistry::new();
        registry.register(Box::new(DescriptorPlugin {
            node_types: vec![NodeTypeDescriptor {
                display_name: String::new(),
                default_size: (0., 0.),
                ..descriptor(from_types.get().as_u128(), "", (0., 0.))
            }],
            per_kind: vec![NodeTypeDescriptor {
                aliases: vec!["per-kind".into()],
                ..descriptor(from_kind.get().as_u128(), "", (0., 0.))
            }],
            kinds: vec![from_kind],
        }));

        let listed: Vec<_> = registry.node_types().collect();
        assert_eq!(listed.len(), 2);
        assert_eq!(
            registry.node_type(from_types).unwrap().display_name,
            "descriptor-plugin"
        );
        assert_eq!(
            registry.node_type(from_types).unwrap().default_size,
            (160., 100.)
        );
        assert_eq!(
            registry.node_type(from_kind).unwrap().display_name,
            "descriptor-plugin"
        );
        assert_eq!(
            registry.node_type(from_kind).unwrap().default_size,
            (160., 100.)
        );
        assert_eq!(
            registry.node_type(from_kind).unwrap().aliases,
            vec!["per-kind"]
        );
        assert_eq!(registry.node_type(KindId::from_u128(0x9999)), None);
    }

    #[test]
    fn node_type_overrides_node_types_entry_for_the_same_kind() {
        let kind = KindId::from_u128(0x1234_5678);
        let mut registry = PluginRegistry::new();
        registry.register(Box::new(DescriptorPlugin {
            node_types: vec![descriptor(kind.get().as_u128(), "from-list", (100., 50.))],
            per_kind: vec![descriptor(kind.get().as_u128(), "from-kind", (210., 90.))],
            kinds: vec![kind],
        }));

        let listed: Vec<_> = registry.node_types().collect();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].display_name, "from-kind");
        assert_eq!(listed[0].default_size, (210., 90.));
        assert_eq!(registry.node_type(kind).unwrap().display_name, "from-kind");
    }
}
