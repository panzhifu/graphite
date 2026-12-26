//! Geometry shared by the creation preview and the committed shape.
//! Group-aware node creation.
use crate::app_state::AppState;
use pg_model::{
    AttrValue, AttributeTarget, Fixed, KindId, NodeId, Point2D, Rect, ResolvedCommand as Cmd,
    SizeAdjust, Transform2D, Vector2D,
};

pub(super) fn default_transform(
    kind: KindId,
    center: Point2D,
    plugins: &pg_model::PluginRegistry,
) -> Transform2D {
    let size = crate::node_registry::NodeKindRegistry::default_size_with(kind, plugins);
    Transform2D {
        position: center - Vector2D::from_f64(size.width.to_f64() / 2., size.height.to_f64() / 2.),
        size,
        ..Transform2D::identity()
    }
}

pub(super) fn child_center(t: Transform2D) -> Point2D {
    Point2D::new(
        t.position.x + t.size.width * Fixed::from_f64(0.5),
        t.position.y + t.size.height * Fixed::from_f64(0.5),
    )
}

fn group_fit_commands(
    document: &pg_model::Document,
    group: NodeId,
    child: NodeId,
    local: Transform2D,
) -> Vec<Cmd> {
    let nodes = document.nodes();
    let Some(group_node) = nodes.get(group) else {
        return Vec::new();
    };
    if !pg_model::auto_fit_of(group_node) {
        return Vec::new();
    }
    let mut combined = Rect::new(local.position, local.size);
    for &member in &group_node.children {
        let Some(node) = nodes.get(member) else {
            return Vec::new();
        };
        combined = combined.union(Rect::new(node.transform.position, node.transform.size));
    }
    let fitted_bounds = combined.inflate(Fixed::from_f64(pg_model::padding_of(group_node)));
    let fitted = Transform2D {
        position: group_node.transform.position + Point2D::ORIGIN.vector_to(fitted_bounds.origin),
        size: fitted_bounds.size,
        ..group_node.transform
    };
    if fitted == group_node.transform {
        return Vec::new();
    }
    let delta = fitted.position.vector_to(group_node.transform.position);
    let mut commands = vec![Cmd::ResizeNode {
        id: group,
        transform: fitted,
        mode: SizeAdjust::Manual,
    }];
    for &member in &group_node.children {
        if let Some(node) = nodes.get(member) {
            let mut transform = node.transform;
            transform.position = transform.position + delta;
            commands.push(Cmd::SetTransform {
                id: member,
                transform,
            });
        }
    }
    let mut child_transform = local;
    child_transform.position = child_transform.position + delta;
    commands.push(Cmd::SetTransform {
        id: child,
        transform: child_transform,
    });
    commands
}

impl AppState {
    /// Find the innermost expanded group that contains a world-space point.
    ///
    /// Group membership is structural (`parent/children`), so creation needs
    /// an explicit target instead of guessing from later hit testing.
    pub(crate) fn group_at(&self, at: Point2D) -> Option<NodeId> {
        let tree = pg_model::build_render_tree(&self.engine, self.plugins());
        tree.visible()
            .filter(|node| pg_model::is_group_id(&self.engine, node.id))
            .filter(|node| node.world_bounds.contains(at))
            .max_by_key(|node| node.depth)
            .map(|node| node.id)
    }

    pub(super) fn add_node_in_group<'a>(
        &mut self,
        group: NodeId,
        transform: Transform2D,
        kind: KindId,
        mode: SizeAdjust,
        attributes: impl IntoIterator<Item = (&'static str, &'a str)>,
    ) -> Option<NodeId> {
        let local = {
            let group_node = self.engine.nodes().get(group)?;
            if !pg_model::is_group(group_node)
                || group_node.flags.contains(pg_model::NodeFlags::LOCKED)
                || !self.engine.is_node_visible(group)
            {
                return None;
            }
            Transform2D {
                position: transform.position
                    - Point2D::ORIGIN.vector_to(group_node.transform.position),
                ..transform
            }
        };
        let id = NodeId::new();
        let mut commands = vec![Cmd::AddNode {
            id,
            kind,
            parent: Some(group),
            position: self.engine.nodes().get(group)?.children.len() as u8,
            transform: local,
        }];
        commands.extend(graphite_notes::initial_command(id, kind, ""));
        if mode == SizeAdjust::Manual {
            commands.push(Cmd::ResizeNode {
                id,
                transform: local,
                mode,
            });
        }
        let ports = crate::seed::ports_for_kind(kind, self.plugins());
        if let Some(ports) = ports.clone() {
            commands.push(Cmd::set_ports(id, ports));
        }
        commands.extend(
            attributes
                .into_iter()
                .map(|(key, value)| Cmd::SetAttribute {
                    target: AttributeTarget::Node(id),
                    key: key.into(),
                    value: AttrValue::Str(value.to_owned()),
                }),
        );
        let child_layout = {
            let mut child =
                pg_model::Node::new(kind, local, pg_model::Revision::new(0, self.actor));
            child.size_adjust = mode;
            if let Some(ports) = ports {
                child
                    .attributes
                    .insert(pg_model::PORTS, pg_model::AttrValue::Ports(ports));
            }
            child.port_layout_size(local.size)
        };
        commands.extend(group_fit_commands(
            &self.engine,
            group,
            id,
            Transform2D {
                size: child_layout,
                ..local
            },
        ));
        self.submit_payloads(commands);
        self.engine.nodes().contains(id).then_some(id)
    }
}
