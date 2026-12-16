//! Port gestures and edge picking share the paths used by the painter.
use crate::wire_path::{crosses, curve, distance, route, segment_distance};
use pg_model::{
    AttrValue, Connection, Document, EdgeFlags, EdgeId, Endpoint, Fixed, KindId, NodeFlags, NodeId,
    Point2D as P, PortDirection as Dir, PortSide as Side, ResolvedCommand as Cmd,
};
use std::collections::{BTreeMap, BTreeSet};

mod slice;

pub const STYLE: &str = "wire.style";

pub struct WireLayout {
    pub ports: BTreeMap<Endpoint, P>,
    pub paths: BTreeMap<EdgeId, Vec<P>>,
    sides: BTreeMap<Endpoint, Side>,
    scale: f64,
}

impl WireLayout {
    pub fn new(doc: &Document, scale: Fixed) -> Self {
        let mut ports = BTreeMap::new();
        let mut sides = BTreeMap::new();
        for (key, n) in doc.nodes().iter() {
            let id = NodeId::from_u128(*key);
            if n.flags.contains(NodeFlags::HIDDEN) {
                continue;
            }
            let Some(bounds) = doc.spatial().bounds_of(id) else {
                continue;
            };
            let r = bounds.rect;
            for side in Side::ALL {
                let group = n.ports().iter().filter(|p| p.side == side);
                let count = group.clone().count();
                for (i, port) in group.enumerate() {
                    let offset = |length: Fixed| {
                        if count == 2 {
                            let gap = (length.to_f64() * 0.25).min(11.);
                            Fixed::from_f64(length.to_f64() * 0.5 + if i == 0 { -gap } else { gap })
                        } else {
                            length * Fixed::from_f64((i + 1) as f64 / (count + 1) as f64)
                        }
                    };
                    let x = r.min().x + offset(r.size.width);
                    let y = r.min().y + offset(r.size.height);
                    let pos = match side {
                        Side::Left => P::new(r.min().x, y),
                        Side::Right => P::new(r.max().x, y),
                        Side::Top => P::new(x, r.min().y),
                        Side::Bottom => P::new(x, r.max().y),
                    };
                    let pin = Endpoint::new(id, &port.id);
                    sides.insert(pin.clone(), side);
                    ports.insert(pin, pos);
                }
            }
        }
        let mut paths = BTreeMap::new();
        for (key, e) in doc.edges().iter() {
            if e.flags.contains(EdgeFlags::HIDDEN) {
                continue;
            }
            let center = |id| {
                doc.nodes()
                    .get(id)
                    .filter(|n| !n.flags.contains(NodeFlags::HIDDEN))
                    .and_then(|_| doc.spatial().bounds_of(id))
                    .map(|b| b.rect.center())
            };
            let (a, b, placement) = if let Some(c) = e.connection() {
                let (Some(&a), Some(&b)) = (ports.get(&c.source), ports.get(&c.target)) else {
                    continue;
                };
                (a, b, [sides[&c.source], sides[&c.target]])
            } else {
                let (Some(a), Some(b)) = (center(e.source), center(e.target)) else {
                    continue;
                };
                (a, b, [Side::Right, Side::Left])
            };
            let style = e
                .attributes
                .get(STYLE)
                .and_then(AttrValue::as_str)
                .unwrap_or("curve");
            let mut path = route(doc, [e.source, e.target], a, b, placement, style);
            path.dedup();
            if path.len() > 1 {
                paths.insert(EdgeId::from_u128(*key), path);
            }
        }
        Self {
            ports,
            sides,
            paths,
            scale: scale.to_f64(),
        }
    }

    pub fn port_at(&self, at: P, snap: bool) -> Option<&Endpoint> {
        let radius = if snap {
            14.
        } else {
            (self.scale * 10.).clamp(1., 7.)
        };
        self.ports
            .iter()
            .map(|(p, &pos)| (p, distance(pos, at) * self.scale))
            .filter(|(_, d)| *d <= radius)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(p, _)| p)
    }
    pub fn edge_at(&self, at: P) -> Option<EdgeId> {
        self.paths
            .iter()
            .flat_map(|(&id, path)| {
                path.windows(2)
                    .map(move |s| (id, segment_distance(at, s[0], s[1])))
            })
            .filter(|(_, d)| *d * self.scale <= 6.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }
}

#[derive(Clone, Debug)]
enum Gesture {
    Slice(slice::Slice),
    Connect {
        fixed: Endpoint,
        output: bool,
        replacing: Option<EdgeId>,
        cursor: P,
        candidate: Option<Endpoint>,
        valid: bool,
    },
    Cut {
        points: Vec<P>,
        ids: BTreeSet<EdgeId>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireHint {
    SplitFailed,
    SelfConnection,
    Direction,
    Incompatible,
    Duplicate,
    Occupied,
    Unavailable,
    Conflict,
}

#[derive(Default, Clone, Debug)]
pub struct Wiring {
    pub selected: Option<EdgeId>,
    gesture: Option<Gesture>,
    pub hint: Option<WireHint>,
}

#[derive(Default)]
pub struct Preview {
    pub points: Vec<P>,
    pub candidate: Option<Endpoint>,
    pub valid: bool,
    pub cut: BTreeSet<EdgeId>,
    pub cut_nodes: BTreeSet<NodeId>,
    pub replacing: Option<EdgeId>,
    pub cutting: bool,
}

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

impl Wiring {
    pub fn cancel(&mut self) {
        self.gesture = None;
        self.hint = None;
    }
    pub fn active(&self) -> bool {
        self.gesture.is_some()
    }
    pub fn preview(&self, layout: &WireLayout) -> Preview {
        match &self.gesture {
            Some(Gesture::Connect {
                fixed,
                output,
                replacing,
                cursor,
                candidate,
                valid,
            }) => {
                let Some(&a) = layout.ports.get(fixed) else {
                    return Preview::default();
                };
                let b = candidate
                    .as_ref()
                    .and_then(|p| layout.ports.get(p))
                    .copied()
                    .unwrap_or(*cursor);
                let side = layout.sides[fixed];
                let other = candidate
                    .as_ref()
                    .and_then(|p| layout.sides.get(p))
                    .copied()
                    .unwrap_or_else(|| side.opposite());
                Preview {
                    points: if *output {
                        curve(a, b, [side, other])
                    } else {
                        curve(b, a, [other, side])
                    },
                    candidate: candidate.clone(),
                    valid: *valid,
                    replacing: *replacing,
                    ..Default::default()
                }
            }
            Some(Gesture::Slice(slice)) => slice.preview(),
            Some(Gesture::Cut { points, ids }) => Preview {
                points: points.clone(),
                cut: ids.clone(),
                cutting: true,
                ..Default::default()
            },
            None => Preview::default(),
        }
    }

    /// None passes the press through to ordinary node selection.
    pub fn press(
        &mut self,
        doc: &Document,
        layout: &WireLayout,
        at: P,
        cut: bool,
        insert: Option<NodeId>,
    ) -> Option<Vec<Cmd>> {
        self.cancel();
        if cut {
            self.selected = None;
            self.gesture = Some(Gesture::Cut {
                points: vec![at],
                ids: BTreeSet::new(),
            });
            return Some(vec![]);
        }
        if let Some(pin) = layout.port_at(at, false) {
            let mut fixed = pin.clone();
            let mut replacing = None;
            if let Some(id) = self.selected
                && let Some(c) = doc.edges().get(id).and_then(|e| e.connection())
            {
                if c.source == *pin {
                    fixed = c.target;
                    replacing = Some(id);
                } else if c.target == *pin {
                    fixed = c.source;
                    replacing = Some(id);
                }
            }
            if replacing.is_none()
                && doc
                    .port(pin)
                    .is_some_and(|p| p.direction == Dir::Input && !p.multiple)
            {
                for (key, e) in doc.edges().iter() {
                    if let Some(c) = e.connection()
                        && c.target == *pin
                        && layout.paths.contains_key(&EdgeId::from_u128(*key))
                    {
                        fixed = c.source;
                        replacing = Some(EdgeId::from_u128(*key));
                        break;
                    }
                }
            }
            let output = doc.port(&fixed)?.direction == Dir::Output;
            self.selected = replacing;
            self.gesture = Some(Gesture::Connect {
                fixed,
                output,
                replacing,
                cursor: at,
                candidate: None,
                valid: false,
            });
            return Some(vec![]);
        }
        self.selected = None;
        if crate::tool::hit_test(doc, at).is_some() {
            return None;
        }
        let id = layout.edge_at(at)?;
        self.selected = Some(id);
        if let Some(node) = insert {
            if let Some(commands) = split(doc, id, node) {
                return Some(commands);
            }
            self.hint = Some(WireHint::SplitFailed);
        }
        Some(vec![])
    }

    pub fn update(&mut self, doc: &Document, layout: &WireLayout, at: P) {
        match &mut self.gesture {
            Some(Gesture::Slice(slice)) => slice.update(doc, layout, at),
            Some(Gesture::Cut { points, ids }) => {
                if let Some(&prev) = points.last()
                    && prev != at
                {
                    for (&id, path) in &layout.paths {
                        if path.windows(2).any(|s| crosses(prev, at, s[0], s[1])) {
                            ids.insert(id);
                        }
                    }
                    points.push(at);
                }
            }
            Some(Gesture::Connect {
                fixed,
                output,
                replacing,
                cursor,
                candidate,
                valid,
            }) => {
                *cursor = at;
                *candidate = layout.port_at(at, true).filter(|p| *p != fixed).cloned();
                *valid = false;
                self.hint = None;
                if let Some(pin) = &candidate {
                    match doc.validate_connection(&connection(fixed, *output, pin), *replacing) {
                        Ok(()) => *valid = true,
                        Err(pg_model::Conflict::Invalid { reason }) => {
                            self.hint = Some(match reason.as_str() {
                                "self connection" => WireHint::SelfConnection,
                                "expected output to input" => WireHint::Direction,
                                "incompatible port types" => WireHint::Incompatible,
                                "duplicate connection" => WireHint::Duplicate,
                                "port already occupied" => WireHint::Occupied,
                                _ => WireHint::Unavailable,
                            });
                        }
                        Err(_) => self.hint = Some(WireHint::Conflict),
                    }
                }
            }
            None => {}
        }
    }

    pub fn release(&mut self, doc: &Document, layout: &WireLayout, at: P) -> Vec<Cmd> {
        self.update(doc, layout, at);
        match self.gesture.take() {
            Some(Gesture::Slice(slice)) => slice.commands(doc),
            Some(Gesture::Cut { ids, .. }) => {
                ids.into_iter().map(|id| Cmd::RemoveEdge { id }).collect()
            }
            Some(Gesture::Connect {
                fixed,
                output,
                replacing,
                candidate: Some(pin),
                valid: true,
                ..
            }) => {
                let connection = connection(&fixed, output, &pin);
                if let Some(id) = replacing {
                    if doc.edges().get(id).and_then(|e| e.connection()).as_ref()
                        == Some(&connection)
                    {
                        return vec![];
                    }
                    vec![Cmd::ReconnectPorts { id, connection }]
                } else {
                    let id = EdgeId::new();
                    vec![Cmd::ConnectPorts {
                        id,
                        kind: KindId::from_u128(1),
                        connection,
                    }]
                }
            }
            _ => vec![],
        }
    }
}

fn split(doc: &Document, id: EdgeId, node: NodeId) -> Option<Vec<Cmd>> {
    let edge = doc.edges().get(id)?;
    let old = edge.connection()?;
    let ports = doc.nodes().get(node)?.ports();
    let find = |dir| {
        ports.iter().filter(|p| p.direction == dir).find_map(|p| {
            let endpoint = Endpoint::new(node, &p.id);
            let c = if dir == Dir::Input {
                Connection {
                    source: old.source.clone(),
                    target: endpoint,
                }
            } else {
                Connection {
                    source: endpoint,
                    target: old.target.clone(),
                }
            };
            doc.validate_connection(&c, Some(id)).ok().map(|_| c)
        })
    };
    let next = EdgeId::new();
    let mut commands = vec![
        Cmd::ReconnectPorts {
            id,
            connection: find(Dir::Input)?,
        },
        Cmd::ConnectPorts {
            id: next,
            kind: edge.kind,
            connection: find(Dir::Output)?,
        },
    ];
    if let Some(value) = edge.attributes.get(STYLE) {
        commands.push(Cmd::SetAttribute {
            target: pg_model::AttributeTarget::Edge(next),
            key: STYLE.into(),
            value: value.clone(),
        });
    }
    Some(commands)
}
