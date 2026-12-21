//! Port definitions are node data. Port IDs are local to a node and stable across renames.
use crate::{
    AttrValue, AttributeTarget, Attributes, Conflict, Document, Edge, EdgeFlags, EdgeId, InverseOp,
    KindId, Node, NodeId, ResolvedCommand, Revision,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const PORTS: &str = "graphite.ports";
pub const ENDPOINTS: &str = "graphite.endpoints";
pub const PORT_VALUES: &str = "graphite.port_values";

/// Edge kind for ordinary node-to-node relationships. Unlike port
/// connections, it stores only `source` and `target`; direction is rendered
/// by the arrow and semantics come from the endpoint node kinds.
pub const DEFAULT_EDGE_KIND: KindId = KindId::from_u128(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PortDirection {
    Input,
    Output,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PortSide {
    Left,
    Right,
    Top,
    Bottom,
}

impl PortSide {
    pub const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Top, Self::Bottom];
    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Port {
    pub id: String,
    pub label: String,
    pub direction: PortDirection,
    pub side: PortSide,
    /// Exact type name or "*" for any type.
    pub data_type: String,
    pub multiple: bool,
    pub required: bool,
    pub default_value: Option<String>,
    pub color: Option<[u8; 3]>,
}

impl Port {
    pub fn on(mut self, side: PortSide) -> Self {
        self.side = side;
        self
    }

    pub fn new(
        id: impl Into<String>,
        direction: PortDirection,
        data_type: impl Into<String>,
    ) -> Self {
        let id = id.into();
        Self {
            label: id.clone(),
            id,
            direction,
            side: if direction == PortDirection::Input {
                PortSide::Left
            } else {
                PortSide::Right
            },
            data_type: data_type.into(),
            multiple: direction == PortDirection::Output,
            required: false,
            default_value: None,
            color: None,
        }
    }
}

/// Independent input/output pairs with stable IDs for horizontal and vertical flow.
pub fn four_sided_ports(input_type: &str, output_type: &str) -> [Port; 4] {
    [
        Port::new("in", PortDirection::Input, input_type),
        Port::new("out", PortDirection::Output, output_type),
        Port::new("in_top", PortDirection::Input, input_type).on(PortSide::Top),
        Port::new("out_bottom", PortDirection::Output, output_type).on(PortSide::Bottom),
    ]
}

/// Whether a node explicitly declares ports. An empty or missing port list
/// opts the node out of port connections and uses ordinary node-to-node edges.
pub fn has_declared_ports(node: &Node) -> bool {
    matches!(
        node.attributes.get(PORTS),
        Some(AttrValue::Ports(ports)) if !ports.is_empty()
    )
}

/// Ports visible on a node. Only an explicit, non-empty list opts a node into
/// port connections; the old implicit four-sided fallback is not used.
pub(super) fn effective_ports(node: &Node) -> &[Port] {
    match node.attributes.get(PORTS) {
        Some(AttrValue::Ports(ports)) => ports,
        _ => &[],
    }
}

impl Node {
    pub fn port_layout_size(&self, mut size: crate::Size2D) -> crate::Size2D {
        for side in PortSide::ALL {
            let n = self.ports().iter().filter(|p| p.side == side).count();
            if n == 0 {
                continue;
            }
            // A pair uses half-step margins, leaving the same footprint as a single pin.
            let length = crate::Fixed::from_f64(if n == 2 { 32. } else { (n + 1) as f64 * 16. });
            match side {
                PortSide::Top | PortSide::Bottom => size.width = size.width.max(length),
                PortSide::Left | PortSide::Right => size.height = size.height.max(length),
            }
        }
        size
    }
    pub fn ports(&self) -> &[Port] {
        effective_ports(self)
    }
    pub fn port(&self, id: &str) -> Option<&Port> {
        self.ports().iter().find(|p| p.id == id)
    }

    /// Whether this node participates in port connections rather than
    /// ordinary node-to-node (`DEFAULT_EDGE_KIND`) connections.
    pub fn has_ports(&self) -> bool {
        has_declared_ports(self)
    }

    /// Last computed values for this node's ports. Absent means the node has
    /// not been executed yet.
    pub fn port_values(&self) -> Option<&crate::PortValues> {
        match self.attributes.get(PORT_VALUES) {
            Some(AttrValue::PortValues(values)) => Some(values),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Endpoint {
    pub node: NodeId,
    pub port: String,
}
impl Endpoint {
    pub fn new(node: NodeId, port: impl Into<String>) -> Self {
        Self {
            node,
            port: port.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub source: Endpoint,
    pub target: Endpoint,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PortPair {
    pub source: String,
    pub target: String,
}

impl Edge {
    pub fn port_pair(&self) -> Option<&PortPair> {
        match self.attributes.get(ENDPOINTS) {
            Some(AttrValue::PortPair(p)) => Some(p),
            _ => None,
        }
    }
    pub fn connection(&self) -> Option<Connection> {
        let p = self.port_pair()?;
        Some(Connection {
            source: Endpoint::new(self.source, &p.source),
            target: Endpoint::new(self.target, &p.target),
        })
    }
}

impl ResolvedCommand {
    pub(crate) fn touches_wiring(&self) -> bool {
        match self {
            Self::ConnectPorts { .. } | Self::ReconnectPorts { .. } | Self::RemoveEdge { .. } => {
                true
            }
            Self::SetAttribute {
                value: AttrValue::Ports(_) | AttrValue::PortPair(_),
                ..
            } => true,
            Self::SetAttribute { target, key, .. } | Self::RemoveAttribute { target, key } => {
                matches!(target, AttributeTarget::Edge(_))
                    || matches!(key.as_str(), PORTS | ENDPOINTS)
            }
            _ => false,
        }
    }

    pub fn set_ports(node: NodeId, ports: Vec<Port>) -> Self {
        Self::SetAttribute {
            target: AttributeTarget::Node(node),
            key: PORTS.into(),
            value: AttrValue::Ports(ports),
        }
    }

    /// Write computed port values through the normal `SetAttribute` path so
    /// execution results are undoable and visible to plugins and agents.
    pub fn set_port_values(node: NodeId, values: crate::PortValues) -> Self {
        Self::SetAttribute {
            target: AttributeTarget::Node(node),
            key: PORT_VALUES.into(),
            value: AttrValue::PortValues(values),
        }
    }
}

fn invalid(reason: &str) -> Conflict {
    Conflict::Invalid {
        reason: reason.into(),
    }
}

impl Document {
    pub(crate) fn check_wiring(&self, cmd: &ResolvedCommand) -> Result<(), Conflict> {
        match cmd {
            ResolvedCommand::ConnectPorts { id, connection, .. }
            | ResolvedCommand::ReconnectPorts { id, connection } => {
                let create = matches!(cmd, ResolvedCommand::ConnectPorts { .. });
                self.check_endpoints(*id, create, connection)
            }
            ResolvedCommand::SetAttribute { target, key, value } => {
                self.validate_port_attribute(target, key, Some(value))
            }
            ResolvedCommand::RemoveAttribute { target, key } => {
                self.validate_port_attribute(target, key, None)
            }
            _ => Ok(()),
        }
    }

    fn check_endpoints(&self, id: EdgeId, create: bool, c: &Connection) -> Result<(), Conflict> {
        if create == self.edges.contains(id) {
            return Err(invalid("unexpected edge identity"));
        }
        self.validate_connection(c, (!create).then_some(id))
    }

    pub fn port(&self, endpoint: &Endpoint) -> Option<&Port> {
        self.nodes.get(endpoint.node)?.port(&endpoint.port)
    }

    /// Whether an ordinary (non-port) edge already connects `source` to
    /// `target` in this direction. Port edges are ignored.
    pub fn has_plain_edge(&self, source: NodeId, target: NodeId) -> bool {
        self.edges
            .iter()
            .any(|(_, e)| e.source == source && e.target == target && e.port_pair().is_none())
    }

    /// Validate a candidate against current edges. When reconnecting, exclude
    /// exactly that edge from duplicate and capacity checks.
    pub fn validate_connection(
        &self,
        c: &Connection,
        replacing: Option<EdgeId>,
    ) -> Result<(), Conflict> {
        if replacing.is_some_and(|id| !self.edges.contains(id)) {
            return Err(invalid("missing edge"));
        }
        if c.source.node == c.target.node {
            return Err(invalid("self connection"));
        }
        let from = self
            .port(&c.source)
            .ok_or_else(|| invalid("missing output port"))?;
        let to = self
            .port(&c.target)
            .ok_or_else(|| invalid("missing input port"))?;
        if from.direction != PortDirection::Output || to.direction != PortDirection::Input {
            return Err(invalid("expected output to input"));
        }
        if from.data_type != "*" && to.data_type != "*" && from.data_type != to.data_type {
            return Err(invalid("incompatible port types"));
        }
        for (key, edge) in self.edges.iter() {
            if replacing == Some(EdgeId::from_u128(*key)) {
                continue;
            }
            let Some(pair) = edge.port_pair() else {
                continue;
            };
            let same_out = edge.source == c.source.node && pair.source == from.id;
            let same_in = edge.target == c.target.node && pair.target == to.id;
            if same_out && same_in {
                return Err(invalid("duplicate connection"));
            }
            if (same_out && !from.multiple) || (same_in && !to.multiple) {
                return Err(invalid("port already occupied"));
            }
        }
        Ok(())
    }

    pub(crate) fn validate_port_attribute(
        &self,
        target: &AttributeTarget,
        key: &str,
        value: Option<&AttrValue>,
    ) -> Result<(), Conflict> {
        if key == ENDPOINTS || matches!(value, Some(AttrValue::PortPair(_))) {
            return Err(invalid("use a port connection command"));
        }
        if key != PORTS && !matches!(value, Some(AttrValue::Ports(_))) {
            return Ok(());
        }
        let AttributeTarget::Node(id) = target else {
            return Err(invalid("ports belong to nodes"));
        };
        let ports: &[Port] = match value {
            Some(AttrValue::Ports(p)) if key == PORTS => p,
            None => &[],
            _ => return Err(invalid("invalid port list")),
        };
        let mut ids = BTreeSet::new();
        if ports
            .iter()
            .any(|p| p.id.trim().is_empty() || p.data_type.trim().is_empty() || !ids.insert(&p.id))
        {
            return Err(invalid("empty port type or invalid port ID"));
        }
        let mut occupied = BTreeSet::new();
        for (_, edge) in self.edges.iter() {
            if edge.source != *id && edge.target != *id {
                continue;
            }
            let Some(c) = edge.connection() else {
                continue;
            };
            let (local, remote, dir) = if edge.source == *id {
                (&c.source, &c.target, PortDirection::Output)
            } else {
                (&c.target, &c.source, PortDirection::Input)
            };
            let p = ports
                .iter()
                .find(|p| p.id == local.port)
                .ok_or_else(|| invalid("disconnect port before removing it"))?;
            let other = self
                .port(remote)
                .ok_or_else(|| invalid("missing remote port"))?;
            if p.direction != dir
                || (!p.multiple && !occupied.insert(&p.id))
                || (p.data_type != "*" && other.data_type != "*" && p.data_type != other.data_type)
            {
                return Err(invalid("schema conflicts with connected ports"));
            }
        }
        Ok(())
    }

    pub(crate) fn apply_connection(
        &mut self,
        id: EdgeId,
        create: Option<KindId>,
        c: &Connection,
        revision: Revision,
    ) -> Result<InverseOp, Conflict> {
        let kind = create.or_else(|| self.edges.get(id).map(|edge| edge.kind));
        if kind == Some(crate::mindmap::BRANCH) {
            return Err(invalid("mind map branches do not use ports"));
        }
        self.check_endpoints(id, create.is_some(), c)?;

        let inverse = if let Some(kind) = create {
            self.edges.insert(
                id,
                Edge {
                    kind,
                    source: c.source.node,
                    target: c.target.node,
                    flags: EdgeFlags::NONE,
                    attributes: Attributes::new(),
                    revision,
                },
            );
            InverseOp::RemoveEdge(id)
        } else {
            let old = self
                .edges
                .get(id)
                .ok_or_else(|| invalid("missing edge"))?
                .clone();
            InverseOp::RestoreEdge { id, edge: old }
        };
        let edge = self
            .edges
            .get_mut(id)
            .ok_or_else(|| invalid("missing edge"))?;
        edge.source = c.source.node;
        edge.target = c.target.node;
        edge.revision = revision;
        edge.attributes.insert(
            ENDPOINTS,
            AttrValue::PortPair(PortPair {
                source: c.source.port.clone(),
                target: c.target.port.clone(),
            }),
        );
        Ok(inverse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_records_require_side_and_preserve_direction() {
        let ports = four_sided_ports("text", "image");
        let bytes = bincode::serialize(&ports).unwrap();
        assert_eq!(bincode::deserialize::<[Port; 4]>(&bytes).unwrap(), ports);
        let mut json = serde_json::to_value(&ports[2]).unwrap();
        assert_eq!(json["direction"], "Input");
        assert_eq!(json["side"], "Top");
        json.as_object_mut().unwrap().remove("side");
        assert!(serde_json::from_value::<Port>(json).is_err());
    }
}
