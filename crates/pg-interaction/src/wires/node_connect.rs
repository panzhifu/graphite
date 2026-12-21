//! Two connection gesture kinds: port-to-port (advanced) and node-to-node
//! (default). Both share preview geometry helpers but produce distinct commands.
use super::{Preview, WireHint, WireLayout, Wiring, anchor, side_of};
use crate::wire_path::curve;
use pg_model::{
    Connection, DEFAULT_EDGE_KIND, Document, EdgeId, Endpoint, NodeId, Point2D as P,
    PortSide as Side, ResolvedCommand as Cmd, is_group_id,
};

fn connection(fixed: &Endpoint, output: bool, moving: &Endpoint) -> Connection {
    let (source, target) = if output {
        (fixed, moving)
    } else {
        (moving, fixed)
    };
    Connection {
        source: source.clone(),
        target: target.clone(),
    }
}

fn port_hint(reason: &str) -> WireHint {
    match reason {
        "self connection" => WireHint::SelfConnection,
        "expected output to input" => WireHint::Direction,
        "incompatible port types" => WireHint::Incompatible,
        "duplicate connection" => WireHint::Duplicate,
        "port already occupied" => WireHint::Occupied,
        _ => WireHint::Unavailable,
    }
}

/// Port-to-port gesture for nodes that explicitly declare ports.
#[derive(Clone, Debug)]
pub(super) struct PortConnect {
    fixed: Endpoint,
    output: bool,
    replacing: Option<EdgeId>,
    cursor: P,
    candidate: Option<Endpoint>,
    valid: bool,
}

impl PortConnect {
    pub(super) fn new(fixed: Endpoint, output: bool, replacing: Option<EdgeId>, cursor: P) -> Self {
        Self {
            fixed,
            output,
            replacing,
            cursor,
            candidate: None,
            valid: false,
        }
    }

    pub(super) fn preview(&self, layout: &WireLayout) -> Preview {
        let Some(&a) = layout.ports.get(&self.fixed) else {
            return Preview::default();
        };
        let b = self
            .candidate
            .as_ref()
            .and_then(|p| layout.ports.get(p))
            .copied()
            .unwrap_or(self.cursor);
        let side = layout.sides[&self.fixed];
        let other = self
            .candidate
            .as_ref()
            .and_then(|p| layout.sides.get(p))
            .copied()
            .unwrap_or_else(|| side.opposite());
        Preview {
            points: if self.output {
                curve(a, b, [side, other])
            } else {
                curve(b, a, [other, side])
            },
            candidate: self.candidate.clone(),
            valid: self.valid,
            replacing: self.replacing,
            ..Default::default()
        }
    }

    pub(super) fn update(
        &mut self,
        doc: &Document,
        layout: &WireLayout,
        at: P,
        hint: &mut Option<WireHint>,
    ) {
        self.cursor = at;
        self.candidate = layout
            .port_at(at, true)
            .filter(|p| **p != self.fixed)
            .cloned();
        self.valid = false;
        *hint = None;
        if let Some(pin) = &self.candidate {
            match doc
                .validate_connection(&connection(&self.fixed, self.output, pin), self.replacing)
            {
                Ok(()) => self.valid = true,
                Err(pg_model::Conflict::Invalid { reason }) => *hint = Some(port_hint(&reason)),
                Err(_) => *hint = Some(WireHint::Conflict),
            }
        }
    }

    pub(super) fn release(self, doc: &Document) -> Vec<Cmd> {
        let Some(pin) = self.candidate.filter(|_| self.valid) else {
            return vec![];
        };
        let connection = connection(&self.fixed, self.output, &pin);
        if let Some(id) = self.replacing {
            if doc.edges().get(id).and_then(|e| e.connection()).as_ref() == Some(&connection) {
                return vec![];
            }
            vec![Cmd::ReconnectPorts { id, connection }]
        } else {
            vec![Cmd::ConnectPorts {
                id: EdgeId::new(),
                kind: DEFAULT_EDGE_KIND,
                connection,
            }]
        }
    }
}

/// Node-body-to-node-body gesture for ordinary portless nodes.
#[derive(Clone, Debug)]
pub(super) struct NodeConnect {
    source: NodeId,
    cursor: P,
    candidate: Option<NodeId>,
    valid: bool,
}

impl NodeConnect {
    pub(super) fn new(source: NodeId, cursor: P) -> Self {
        Self {
            source,
            cursor,
            candidate: None,
            valid: false,
        }
    }

    pub(super) fn candidate_node(&self) -> Option<NodeId> {
        self.candidate
    }

    pub(super) fn is_valid(&self) -> bool {
        self.valid
    }

    pub(super) fn preview(&self, doc: &Document, _layout: &WireLayout) -> Preview {
        Preview {
            points: self.points(doc),
            candidate_node: self.candidate,
            valid: self.valid,
            ..Default::default()
        }
    }

    fn points(&self, doc: &Document) -> Vec<P> {
        let Some(a_center) = doc
            .spatial()
            .bounds_of(self.source)
            .map(|b| b.rect.center())
        else {
            return vec![];
        };
        let target_center = self
            .candidate
            .and_then(|id| doc.spatial().bounds_of(id).map(|b| b.rect.center()))
            .unwrap_or(self.cursor);
        let a = anchor(
            a_center,
            target_center,
            doc.spatial().bounds_of(self.source).map(|b| b.rect),
        );
        let b = self
            .candidate
            .map(|id| {
                anchor(
                    target_center,
                    a,
                    doc.spatial().bounds_of(id).map(|b| b.rect),
                )
            })
            .unwrap_or(self.cursor);
        let sa = side_of(self.source, a, doc).unwrap_or(Side::Right);
        let sb = self
            .candidate
            .and_then(|id| side_of(id, b, doc))
            .unwrap_or_else(|| sa.opposite());
        curve(a, b, [sa, sb])
    }

    pub(super) fn update(
        &mut self,
        doc: &Document,
        layout: &WireLayout,
        at: P,
        hint: &mut Option<WireHint>,
    ) {
        self.cursor = at;
        let hit = layout.node_at(doc, at);
        self.candidate = hit.filter(|&id| valid_plain_edge(doc, self.source, id));
        self.valid = self.candidate.is_some();
        *hint = match hit {
            Some(target) if target == self.source => Some(WireHint::SelfConnection),
            Some(target) if !self.valid => Some(plain_hint(doc, self.source, target)),
            _ => None,
        };
    }

    pub(super) fn release(self, _doc: &Document) -> Vec<Cmd> {
        let Some(target) = self.candidate.filter(|_| self.valid) else {
            return vec![];
        };
        vec![Cmd::AddEdge {
            id: EdgeId::new(),
            kind: DEFAULT_EDGE_KIND,
            source: self.source,
            target,
        }]
    }
}

fn valid_plain_edge(doc: &Document, source: NodeId, target: NodeId) -> bool {
    source != target
        && !is_group_id(doc, source)
        && !is_group_id(doc, target)
        && doc.is_node_visible(source)
        && doc.is_node_visible(target)
        && !doc.has_plain_edge(source, target)
}

fn plain_hint(doc: &Document, source: NodeId, target: NodeId) -> WireHint {
    if source == target {
        WireHint::SelfConnection
    } else if doc.has_plain_edge(source, target) {
        WireHint::Duplicate
    } else {
        WireHint::Unavailable
    }
}

/// Install a node-body connection gesture when no port was hit.
pub(super) fn begin_node_connect(
    wiring: &mut Wiring,
    doc: &Document,
    layout: &WireLayout,
    at: P,
) -> Option<Vec<Cmd>> {
    let source = layout.node_at(doc, at)?;
    wiring.selected = None;
    wiring.hint = None;
    wiring.gesture = Some(super::Gesture::ConnectNodes(NodeConnect::new(source, at)));
    Some(vec![])
}
