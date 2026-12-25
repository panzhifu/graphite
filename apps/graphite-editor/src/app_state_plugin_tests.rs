//! Test fixtures and end-to-end tests for node kinds registered by plugins.

use crate::app_state::{AppState, tests::test_state};
use pg_model::{
    Color, ComponentSchema, KindId, NodeTypeDescriptor, NodeView, Plugin, PluginRegistry, Port,
    PortDirection, PortSide, RenderDescriptor, Stroke,
};
use std::sync::Arc;

pub(crate) const MODEL_KIND: u128 = 0x1234_5678;
pub(crate) const HIDDEN_KIND: u128 = 0x1234_5679;

/// Minimal plugin exposing one creatable node kind and one internal kind.
pub(crate) struct TestPlugin;

impl TestPlugin {
    pub(crate) fn descriptor(
        kind: u128,
        display_name: &str,
        creatable: bool,
    ) -> NodeTypeDescriptor {
        NodeTypeDescriptor {
            kind: KindId::from_u128(kind),
            display_name: display_name.into(),
            icon: None,
            default_size: (210.0, 90.0),
            aliases: vec!["model".into(), "llm".into(), "模型".into()],
            creatable,
            ports: Some(vec![
                Port::new("prompt", PortDirection::Input, "text").on(PortSide::Left),
                Port::new("response", PortDirection::Output, "text").on(PortSide::Right),
            ]),
        }
    }

    pub(crate) fn registry() -> Arc<PluginRegistry> {
        let mut plugins = crate::seed::seed_document().1;
        plugins.register(Box::new(Self));
        Arc::new(plugins)
    }
}

impl Plugin for TestPlugin {
    fn id(&self) -> &str {
        "test-model-plugin"
    }

    fn node_kinds(&self) -> Vec<KindId> {
        vec![
            KindId::from_u128(MODEL_KIND),
            KindId::from_u128(HIDDEN_KIND),
        ]
    }

    fn node_types(&self) -> Vec<NodeTypeDescriptor> {
        vec![Self::descriptor(MODEL_KIND, "模型节点", true)]
    }

    fn node_type(&self, kind: KindId) -> Option<NodeTypeDescriptor> {
        match kind.get().as_u128() {
            MODEL_KIND => Some(Self::descriptor(MODEL_KIND, "模型节点", true)),
            HIDDEN_KIND => Some(Self::descriptor(HIDDEN_KIND, "内部模型", false)),
            _ => None,
        }
    }

    fn component_schemas(&self) -> Vec<ComponentSchema> {
        Vec::new()
    }

    fn render(&self, view: &NodeView) -> Option<RenderDescriptor> {
        (view.kind.get().as_u128() == MODEL_KIND).then(|| RenderDescriptor::Rect {
            corner_radius: 12,
            fill: Some(Color::rgba(20, 40, 80, 255)),
            stroke: Some(Stroke {
                color: Color::rgba(200, 220, 255, 255),
                width: 2,
            }),
        })
    }
}

/// Build an `AppState` whose engine shares the test plugin registry.
pub(crate) fn state_with_plugins() -> AppState {
    let mut state = test_state();
    state.engine.replace_plugins(TestPlugin::registry());
    state
}

#[test]
fn plugin_kind_creation_uses_descriptor_size_ports_and_render() {
    use crate::canvas_view::canvas_layout;
    use pg_model::{Point2D, Size2D};

    let mut state = state_with_plugins();
    let kind = KindId::from_u128(MODEL_KIND);
    let center = Point2D::from_f64(320., 180.);
    let descriptor = state.plugins().node_type(kind).unwrap().clone();

    // Both palette/context-menu creation (create_kind_at) and measured creation
    // must use the plugin's default size and port layout.
    for id in [
        state.create_kind_at(kind, center),
        state.create_measured(kind, center, |_| (0., 18.)),
    ] {
        let node = state.engine.nodes().get(id).unwrap();
        assert_eq!(node.kind, kind);
        assert_eq!(
            node.transform.size,
            Size2D::from_f64(descriptor.default_size.0, descriptor.default_size.1)
        );
        assert_eq!(node.ports(), descriptor.ports.clone().unwrap());
        let layout = canvas_layout(&state, |_, _| (0., 18.));
        assert_eq!(
            layout.spatial().bounds_of(id).unwrap().rect.center(),
            center
        );
    }

    let root = state.create_kind_at(kind, center);
    let tree = pg_model::build_render_tree(&state.engine, state.plugins());
    assert_eq!(
        tree.get(root).unwrap().descriptor,
        RenderDescriptor::Rect {
            corner_radius: 12,
            fill: Some(Color::rgba(20, 40, 80, 255)),
            stroke: Some(Stroke {
                color: Color::rgba(200, 220, 255, 255),
                width: 2,
            }),
        }
    );

    // Text lives in the canonical CRDT buffer shared by built-in nodes.
    state.set_node_text(root, "模型说明");
    assert_eq!(state.engine.text_of(root), "模型说明");

    assert!(state.undo());
    assert_eq!(state.engine.text_of(root), "");
}

#[test]
fn plugin_kind_is_creatable_from_registry_and_blank_menu() {
    use crate::{
        context_menu::{Action, State as MenuState, label},
        node_registry::{COMPOSITE, NodeKindRegistry},
    };

    let state = state_with_plugins();
    let plugins = state.plugins();
    let kind = KindId::from_u128(MODEL_KIND);

    let creatable = NodeKindRegistry::creatable_with(plugins);
    let entry = creatable.iter().find(|e| e.kind() == kind).unwrap();
    assert_eq!(entry.name(), "模型节点");
    assert_eq!(entry.aliases(), "model llm 模型");
    assert_eq!(entry.category(), crate::i18n::ui().category_plugin);

    let menu = MenuState::new((10., 20.), pg_model::Point2D::ORIGIN, None).with_plugins(plugins);
    let item = menu
        .items
        .iter()
        .find(|item| item.action == Action::Create(MODEL_KIND))
        .copied();
    assert_eq!(
        item,
        Some(crate::context_menu::Item {
            action: Action::Create(MODEL_KIND)
        })
    );
    assert_eq!(label(item.unwrap(), plugins), "模型节点");
    assert!(
        menu.items
            .iter()
            .all(|item| item.action != Action::Create(HIDDEN_KIND))
    );

    // Built-in kinds never get duplicated by a plugin descriptor with the same ID.
    let mut colliding = crate::seed::seed_document().1;
    colliding.register(Box::new(CollidingKindPlugin));
    let builtin_count = NodeKindRegistry::creatable_with(&PluginRegistry::new())
        .iter()
        .filter(|e| e.id() == COMPOSITE)
        .count();
    assert_eq!(builtin_count, 1);
    assert_eq!(
        NodeKindRegistry::creatable_with(&colliding)
            .iter()
            .filter(|e| e.id() == COMPOSITE)
            .count(),
        1
    );
    assert_eq!(
        colliding
            .node_type(graphite_notes::COMPOSITE_KIND)
            .unwrap()
            .display_name,
        "模型节点"
    );
    assert_eq!(
        NodeKindRegistry::kind_name_with(graphite_notes::COMPOSITE_KIND, &colliding),
        NodeKindRegistry::kind_name_with(graphite_notes::COMPOSITE_KIND, &PluginRegistry::new())
    );
}

/// Plugin that claims a built-in kind ID; built-in entries must stay canonical.
pub(crate) struct CollidingKindPlugin;

impl Plugin for CollidingKindPlugin {
    fn id(&self) -> &str {
        "colliding-plugin"
    }
    fn node_kinds(&self) -> Vec<KindId> {
        vec![graphite_notes::COMPOSITE_KIND]
    }
    fn node_types(&self) -> Vec<NodeTypeDescriptor> {
        vec![TestPlugin::descriptor(
            graphite_notes::COMPOSITE_KIND.get().as_u128(),
            "模型节点",
            true,
        )]
    }
    fn component_schemas(&self) -> Vec<ComponentSchema> {
        Vec::new()
    }
}

#[test]
fn plugin_kind_appears_in_display_names() {
    use crate::{canvas_view::canvas_layout, panels::display_names};
    use pg_model::Point2D;

    let mut state = state_with_plugins();
    let kind = KindId::from_u128(MODEL_KIND);
    let id = state.create_kind_at(kind, Point2D::from_f64(100., 100.));
    let doc = canvas_layout(&state, |_, _| (0., 18.));

    let names = display_names(&doc, state.plugins());
    assert_eq!(names.get(&id).map(String::as_str), Some("模型节点 1"));
}

#[test]
fn non_creatable_plugin_kind_is_still_identifiable_by_name() {
    use crate::node_registry::NodeKindRegistry;
    use pg_model::KindId;

    let state = state_with_plugins();
    let plugins = state.plugins();
    let hidden = KindId::from_u128(HIDDEN_KIND);

    assert!(
        NodeKindRegistry::creatable_with(plugins)
            .iter()
            .all(|e| e.kind() != hidden)
    );
    assert_eq!(
        NodeKindRegistry::kind_name_with(hidden, plugins),
        "内部模型"
    );
    assert_eq!(plugins.node_type(hidden).unwrap().display_name, "内部模型");
}

#[test]
fn plugin_kind_child_creation_and_undo_round_trip() {
    use pg_model::{Point2D, Size2D};

    let mut state = state_with_plugins();
    let kind = KindId::from_u128(MODEL_KIND);
    let root = state.create_kind_at(kind, Point2D::ORIGIN);
    let child = state.create_child_node(root, kind).unwrap();
    let size = Size2D::from_f64(210., 90.);
    assert_eq!(state.engine.nodes().get(child).unwrap().kind, kind);
    assert_eq!(
        state.engine.nodes().get(child).unwrap().transform.size,
        size
    );
    assert_eq!(
        state.engine.nodes().get(child).unwrap().ports(),
        state
            .plugins()
            .node_type(kind)
            .unwrap()
            .ports
            .clone()
            .unwrap()
    );

    let bytes = state.engine.to_bytes().unwrap();
    let reloaded = pg_model::Document::from_bytes(&bytes).unwrap();
    assert_eq!(reloaded.nodes().get(child).unwrap().kind, kind);
    assert_eq!(
        crate::panels::display_names(&reloaded, state.plugins()).get(&child),
        Some(&"模型节点 2".to_string())
    );
}
