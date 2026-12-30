//! Tests for the host-side plugin contract.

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

struct ToolPlugin;

impl Plugin for ToolPlugin {
    fn id(&self) -> &str {
        "plugin.tool-demo"
    }
    fn node_kinds(&self) -> Vec<KindId> {
        vec![]
    }
    fn component_schemas(&self) -> Vec<ComponentSchema> {
        vec![]
    }
    fn plugin_tools(&self) -> Vec<PluginToolDescriptor> {
        vec![PluginToolDescriptor {
            plugin_id: self.id().into(),
            id: "plugin.tool-demo.echo".into(),
            label: "Echo".into(),
            description: "Echo input".into(),
            parameters: serde_json::json!({"type": "object"}),
            risk: "read".into(),
            ..Default::default()
        }]
    }
    fn call_plugin_tool(&self, tool: &str, arguments: &Value) -> Result<Value, ValidationError> {
        if tool != "plugin.tool-demo.echo" {
            return Err(ValidationError {
                reason: "unknown tool".into(),
            });
        }
        Ok(arguments.clone())
    }
}

#[test]
fn registry_routes_standalone_plugin_tools() {
    let mut registry = PluginRegistry::new();
    registry.register(Box::new(ToolPlugin));
    assert_eq!(registry.plugin_tools().len(), 1);
    assert_eq!(
        registry.plugin_tool("plugin.tool-demo.echo").unwrap().risk,
        "read"
    );
    let input = serde_json::json!({"text": "hi"});
    assert_eq!(
        registry
            .call_plugin_tool("plugin.tool-demo.echo", &input)
            .unwrap()
            .unwrap(),
        input
    );
    assert!(
        registry
            .call_plugin_tool("plugin.missing", &input)
            .is_none()
    );
}

#[test]
fn registry_rejects_invalid_and_duplicate_plugin_tools() {
    struct InvalidPlugin(&'static str, &'static str);
    impl Plugin for InvalidPlugin {
        fn id(&self) -> &str {
            "plugin.invalid"
        }
        fn node_kinds(&self) -> Vec<KindId> {
            vec![]
        }
        fn component_schemas(&self) -> Vec<ComponentSchema> {
            vec![]
        }
        fn plugin_tools(&self) -> Vec<PluginToolDescriptor> {
            vec![PluginToolDescriptor {
                plugin_id: self.0.into(),
                id: self.1.into(),
                label: "Bad".into(),
                description: "Bad".into(),
                parameters: serde_json::json!({"type": "object"}),
                risk: "read".into(),
                ..Default::default()
            }]
        }
    }
    let mut registry = PluginRegistry::new();
    registry.register(Box::new(InvalidPlugin("other", "plugin.invalid.tool")));
    assert!(registry.is_empty());
    registry.register(Box::new(InvalidPlugin("plugin.invalid", "bad-prefix")));
    assert!(registry.is_empty());
    registry.register(Box::new(ToolPlugin));
    assert_eq!(registry.len(), 1);
}
