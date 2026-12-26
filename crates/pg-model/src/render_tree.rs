//! Render tree construction.
//!
//! The host walks the document, asks plugins for declarative render
//! descriptors, and produces a flat, ordered list of render items in world
//! coordinates. Plugins never see the document and never draw pixels.

use pg_geometry::{Rect, Transform2D};
use serde::{Deserialize, Serialize};

use crate::{
    Document, NodeFlags, NodeId, NodeView, PluginRegistry, RenderDescriptor, compute_world_bounds,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderNode {
    pub id: NodeId,
    /// Depth-first index; larger values are drawn on top.
    pub order: u32,
    pub depth: u32,
    pub world_bounds: Rect,
    /// Screen-space bounds after camera projection; `None` when built without
    /// a camera.
    pub screen_bounds: Option<Rect>,
    pub local_transform: Transform2D,
    pub descriptor: RenderDescriptor,
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RenderTree {
    pub nodes: Vec<RenderNode>,
}

impl RenderTree {
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Visible nodes in draw order (bottom to top).
    pub fn visible(&self) -> impl Iterator<Item = &RenderNode> {
        self.nodes.iter().filter(|node| !node.hidden)
    }

    pub fn get(&self, id: NodeId) -> Option<&RenderNode> {
        self.nodes.iter().find(|node| node.id == id)
    }
}

/// Build a render tree from the whole document.
pub fn build_render_tree(document: &Document, plugins: &PluginRegistry) -> RenderTree {
    let mut tree = RenderTree::default();
    let mut order = 0u32;
    for &root in document.roots() {
        build_node(root, 0, document, plugins, &mut tree, &mut order);
    }
    tree
}

/// Build a render tree for a viewport: nodes whose world bounds intersect the
/// rectangle are included, with their ancestors for context.
pub fn build_render_tree_for_viewport(
    document: &Document,
    plugins: &PluginRegistry,
    viewport: Rect,
) -> RenderTree {
    let visible = document.query_rect(viewport);
    let mut included = std::collections::BTreeSet::new();
    for id in visible {
        included.insert(id);
        for ancestor in document.query_ancestors(id) {
            included.insert(ancestor);
        }
    }

    let context = FilterContext {
        document,
        plugins,
        viewport: &viewport,
        included: &included,
    };
    let mut tree = RenderTree::default();
    let mut order = 0u32;
    for &root in document.roots() {
        if !included.contains(&root) {
            continue;
        }
        build_filtered_node(root, 0, &context, &mut tree, &mut order);
    }
    tree
}

/// Build a render tree through a camera: culls with the camera's visible world
/// rectangle and projects every node's bounds into screen space.
pub fn build_render_tree_for_camera(
    document: &Document,
    plugins: &PluginRegistry,
    camera: &pg_geometry::Camera,
    viewport_size: pg_geometry::Size2D,
) -> RenderTree {
    let world_rect = camera.visible_world_rect(viewport_size);
    let mut tree = build_render_tree_for_viewport(document, plugins, world_rect);
    for node in &mut tree.nodes {
        let min = camera.world_to_screen(node.world_bounds.min(), viewport_size);
        let max = camera.world_to_screen(node.world_bounds.max(), viewport_size);
        node.screen_bounds = Some(Rect::from_min_max(min, max));
    }
    tree
}

fn build_node(
    id: NodeId,
    depth: u32,
    document: &Document,
    plugins: &PluginRegistry,
    tree: &mut RenderTree,
    order: &mut u32,
) {
    let Some(node) = document.nodes().get(id) else {
        return;
    };
    if let Some(descriptor) = descriptor_for(id, node, document, plugins) {
        let hidden = !document.is_node_visible(id);
        tree.nodes.push(RenderNode {
            id,
            order: *order,
            depth,
            world_bounds: compute_world_bounds(id, document.nodes())
                .map(|bounds| bounds.rect)
                .unwrap_or_default(),
            screen_bounds: None,
            local_transform: node.transform,
            descriptor,
            hidden,
        });
        *order += 1;
    }
    for &child in &node.children {
        build_node(child, depth + 1, document, plugins, tree, order);
    }
}

struct FilterContext<'a> {
    document: &'a Document,
    plugins: &'a PluginRegistry,
    viewport: &'a Rect,
    included: &'a std::collections::BTreeSet<NodeId>,
}

fn build_filtered_node(
    id: NodeId,
    depth: u32,
    context: &FilterContext<'_>,
    tree: &mut RenderTree,
    order: &mut u32,
) {
    let Some(node) = context.document.nodes().get(id) else {
        return;
    };
    if let Some(descriptor) = descriptor_for(id, node, context.document, context.plugins) {
        let bounds = context
            .document
            .spatial()
            .bounds_of(id)
            .map(|bounds| bounds.rect)
            .unwrap_or_else(|| {
                compute_world_bounds(id, context.document.nodes())
                    .map(|bounds| bounds.rect)
                    .unwrap_or_default()
            });
        tree.nodes.push(RenderNode {
            id,
            order: *order,
            depth,
            world_bounds: bounds,
            screen_bounds: None,
            local_transform: node.transform,
            descriptor,
            hidden: !context.document.is_node_visible(id) || !bounds.intersects(*context.viewport),
        });
        *order += 1;
    }
    for &child in &node.children {
        if context.included.contains(&child) {
            build_filtered_node(child, depth + 1, context, tree, order);
        }
    }
}

fn descriptor_for(
    id: NodeId,
    node: &crate::Node,
    document: &Document,
    plugins: &PluginRegistry,
) -> Option<RenderDescriptor> {
    let mut view_attrs = node.attributes.clone();
    // The CRDT text buffer is the canonical text store; project it into the
    // plugin-visible "label" attribute so renderers read a single source.
    let crdt_text = document.text_of(id);
    if !crdt_text.is_empty() {
        view_attrs.insert("label", crate::AttrValue::Str(crdt_text));
    }
    let view = NodeView {
        id,
        kind: node.kind,
        transform: node.transform,
        hidden: !document.is_node_visible(id),
        locked: node.flags.contains(NodeFlags::LOCKED),
        attributes: view_attrs,
        content: plugins.view_content(node),
        components: document.components().components_for_node(id),
        tags: node.tags.clone(),
    };
    plugins.render(&view).or_else(|| {
        (!plugins.recognizes_kind(node.kind)).then_some(RenderDescriptor::Rect {
            corner_radius: 4,
            fill: Some(crate::Color::rgba(128, 128, 128, 32)),
            stroke: Some(crate::Stroke {
                color: crate::Color::rgba(128, 128, 128, 180),
                width: 1,
            }),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, ActorId, AttrValue, Attributes, Color, Command, ComponentId, ComponentSchema,
        Decision, DocumentId, EventId, FieldDef, FieldType, KindId, Plugin, Policy, Principal,
        PrincipalKind, ResolvedCommand, Revision, Transaction, TransactionId, Transform2D,
        ValidationError,
    };

    fn engine_document() -> Document {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::Agent);
        principal
            .attributes
            .insert("role", AttrValue::Str("test".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create],
        });
        let tx = TransactionId::from_u128(1);
        document
            .commit(Transaction::new(
                tx,
                actor,
                vec![
                    Command::new(
                        EventId::new(),
                        tx,
                        actor,
                        Revision::new(1, actor),
                        vec![],
                        ResolvedCommand::AddNode {
                            id: NodeId::from_u128(1),
                            kind: KindId::from_u128(1),
                            parent: None,
                            position: 0,
                            transform: Transform2D::at(10.0, 20.0, 100.0, 50.0),
                        },
                    ),
                    Command::new(
                        EventId::new(),
                        tx,
                        actor,
                        Revision::new(2, actor),
                        vec![],
                        ResolvedCommand::AddNode {
                            id: NodeId::from_u128(2),
                            kind: KindId::from_u128(1),
                            parent: Some(NodeId::from_u128(1)),
                            position: 0,
                            transform: Transform2D::at(5.0, 5.0, 20.0, 20.0),
                        },
                    ),
                ],
            ))
            .unwrap();
        document
    }

    struct ShapePlugin;
    impl Plugin for ShapePlugin {
        fn id(&self) -> &str {
            "shape"
        }
        fn node_kinds(&self) -> Vec<KindId> {
            vec![KindId::from_u128(1)]
        }
        fn component_schemas(&self) -> Vec<ComponentSchema> {
            vec![ComponentSchema {
                id: ComponentId::from_u128(1),
                kind: KindId::from_u128(1),
                version: 1,
                fields: vec![FieldDef {
                    name: "label".into(),
                    field_type: FieldType::Str,
                    required: true,
                }],
            }]
        }
        fn render(&self, _view: &NodeView) -> Option<RenderDescriptor> {
            Some(RenderDescriptor::Rect {
                corner_radius: 4,
                fill: Some(Color::rgba(20, 40, 60, 255)),
                stroke: None,
            })
        }
        fn validate(
            &self,
            _actor: ActorId,
            _action: Action,
            _command: &ResolvedCommand,
        ) -> Result<(), ValidationError> {
            Ok(())
        }
    }

    #[test]
    fn build_tree_produces_descriptors_in_draw_order() {
        let document = engine_document();
        let mut plugins = PluginRegistry::new();
        plugins.register(Box::new(ShapePlugin));
        let tree = build_render_tree(&document, &plugins);

        assert_eq!(tree.len(), 2);
        assert_eq!(tree.nodes[0].id, NodeId::from_u128(1));
        assert_eq!(tree.nodes[1].id, NodeId::from_u128(2));
        assert_eq!(tree.nodes[0].depth, 0);
        assert_eq!(tree.nodes[1].depth, 1);
        assert!(matches!(
            tree.nodes[0].descriptor,
            RenderDescriptor::Rect { .. }
        ));
        assert_eq!(
            tree.nodes[0].world_bounds.origin,
            pg_geometry::Point2D::from_f64(10.0, 20.0)
        );
    }

    #[test]
    fn viewport_build_includes_intersecting_and_marks_outside_hidden() {
        let document = engine_document();
        let mut plugins = PluginRegistry::new();
        plugins.register(Box::new(ShapePlugin));

        let intersecting = Rect::new(
            pg_geometry::Point2D::from_f64(0.0, 0.0),
            pg_geometry::Size2D::from_f64(50.0, 50.0),
        );
        let tree = build_render_tree_for_viewport(&document, &plugins, intersecting);
        assert_eq!(tree.visible().count(), 2);
        assert!(!tree.get(NodeId::from_u128(1)).unwrap().hidden);

        let outside = Rect::new(
            pg_geometry::Point2D::from_f64(500.0, 500.0),
            pg_geometry::Size2D::from_f64(50.0, 50.0),
        );
        let tree = build_render_tree_for_viewport(&document, &plugins, outside);
        assert_eq!(tree.len(), 0);
    }

    #[test]
    fn camera_build_projects_bounds_to_screen() {
        let document = engine_document();
        let mut plugins = PluginRegistry::new();
        plugins.register(Box::new(ShapePlugin));
        let camera = pg_geometry::Camera::default();
        let viewport = pg_geometry::Size2D::from_f64(800.0, 600.0);
        let tree = build_render_tree_for_camera(&document, &plugins, &camera, viewport);
        assert_eq!(tree.len(), 2);
        let first = &tree.nodes[0];
        let screen = first.screen_bounds.unwrap();
        let expected = camera.world_to_screen(first.world_bounds.min(), viewport);
        assert_eq!(screen.origin, expected);
    }
}
