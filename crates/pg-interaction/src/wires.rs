//! Port gestures and edge picking share the paths used by the painter.
use crate::wire_path::{crosses, distance, route, segment_distance};
use pg_model::{
    AttrValue, Connection, Document, EdgeId, Endpoint, Fixed, NodeId, Point2D as P,
    PortDirection as Dir, PortSide as Side, Rect, ResolvedCommand as Cmd, has_declared_ports,
    is_group_id,
};
use std::collections::{BTreeMap, BTreeSet};

mod node_connect;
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
            if !doc.is_node_visible(id) {
                continue;
            }
            let Some(bounds) = doc.spatial().bounds_of(id) else {
                continue;
            };
            let r = bounds.rect;
            if has_declared_ports(n) {
                for side in Side::ALL {
                    let group = n.ports().iter().filter(|p| p.side == side);
                    let count = group.clone().count();
                    for (i, port) in group.enumerate() {
                        let offset = |length: Fixed| {
                            if count == 2 {
                                let gap = (length.to_f64() * 0.25).min(11.);
                                Fixed::from_f64(
                                    length.to_f64() * 0.5 + if i == 0 { -gap } else { gap },
                                )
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
        }
        let mut paths = BTreeMap::new();
        for (key, e) in doc.edges().iter() {
            let id = EdgeId::from_u128(*key);
            if !doc.is_edge_visible(id) {
                continue;
            }
            let center = |id| doc.spatial().bounds_of(id).map(|b| b.rect.center());
            let (a, b, placement) = if let Some(c) = e.connection() {
                let (Some(&a), Some(&b)) = (ports.get(&c.source), ports.get(&c.target)) else {
                    continue;
                };
                (a, b, [sides[&c.source], sides[&c.target]])
            } else {
                let (Some(a), Some(b)) = (center(e.source), center(e.target)) else {
                    continue;
                };
                if e.kind == pg_model::mindmap::BRANCH || e.port_pair().is_none() {
                    (a, b, [Side::Right, Side::Left])
                } else {
                    let a = anchor(a, b, doc.spatial().bounds_of(e.source).map(|b| b.rect));
                    let b = anchor(b, a, doc.spatial().bounds_of(e.target).map(|b| b.rect));
                    let sa = side_of(e.source, a, doc).unwrap_or(Side::Right);
                    let sb = side_of(e.target, b, doc).unwrap_or(Side::Left);
                    (a, b, [sa, sb])
                }
            };
            let style = e
                .attributes
                .get(STYLE)
                .and_then(AttrValue::as_str)
                .unwrap_or("curve");
            let mut path = route(doc, [e.source, e.target], a, b, placement, style);
            path.dedup();
            if path.len() > 1 {
                paths.insert(id, path);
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
    /// Find a visible, non-group node whose world bounds contain `at`.
    /// Prefers the topmost (last-indexed) then smallest node so nested nodes
    /// win over their containers.
    pub fn node_at(&self, doc: &Document, at: P) -> Option<NodeId> {
        doc.spatial()
            .query_point(at)
            .into_iter()
            .filter(|&id| doc.is_node_visible(id) && !is_group_id(doc, id))
            .filter_map(|id| Some((id, doc.spatial().bounds_of(id)?.rect)))
            .filter(|(_, r)| r.contains(at))
            .max_by(|(a, ra), (b, rb)| {
                a.cmp(b).then_with(|| {
                    let area = |r: Rect| r.size.width * r.size.height;
                    area(*rb).cmp(&area(*ra))
                })
            })
            .map(|(id, _)| id)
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

/// Intersection of the center-to-center ray with a node's rectangular
/// boundary, slightly outside the box so arrows and line caps stay visible.
pub(super) fn anchor(from: P, to: P, rect: Option<Rect>) -> P {
    let Some(rect) = rect else {
        return from;
    };
    let center = rect.center();
    let delta = center.vector_to(to);
    let dx = delta.x.to_f64();
    let dy = delta.y.to_f64();
    if dx == 0. && dy == 0. {
        return from;
    }
    let half_w = (rect.size.width.to_f64() * 0.5 + 3.).max(1.);
    let half_h = (rect.size.height.to_f64() * 0.5 + 3.).max(1.);
    let scale = (half_w / dx.abs()).min(half_h / dy.abs());
    P::from_f64(
        center.x.to_f64() + dx * scale,
        center.y.to_f64() + dy * scale,
    )
}

/// Which side of `rect` an anchored boundary point lies on.
pub(super) fn side_of(id: NodeId, at: P, doc: &Document) -> Option<Side> {
    let r = doc.spatial().bounds_of(id)?.rect;
    let center = r.center();
    let dx = at.x - center.x;
    let dy = at.y - center.y;
    let eps = Fixed::from_f64(1.);
    if dx.abs() >= dy.abs() {
        Some(if dx >= Fixed::ZERO {
            Side::Right
        } else {
            Side::Left
        })
    } else if dy >= eps {
        Some(Side::Bottom)
    } else if dy <= -eps {
        Some(Side::Top)
    } else {
        Some(Side::Right)
    }
}

#[derive(Clone, Debug)]
enum Gesture {
    Slice(slice::Slice),
    Connect(node_connect::PortConnect),
    ConnectNodes(node_connect::NodeConnect),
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
    pub candidate_node: Option<NodeId>,
    pub cut: BTreeSet<EdgeId>,
    pub cut_nodes: BTreeSet<NodeId>,
    pub replacing: Option<EdgeId>,
    pub cutting: bool,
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
            Some(Gesture::ConnectNodes(g)) => Preview {
                candidate_node: g.candidate_node(),
                valid: g.is_valid(),
                ..Default::default()
            },
            _ => self.preview_with_doc(None, layout),
        }
    }

    /// Preview that also renders node-to-node gestures; pass the current
    /// document from `pg-app` so boundary anchoring can use node rectangles.
    pub fn preview_with_doc(&self, doc: Option<&Document>, layout: &WireLayout) -> Preview {
        match &self.gesture {
            Some(Gesture::Connect(g)) => g.preview(layout),
            Some(Gesture::ConnectNodes(g)) => {
                if let Some(doc) = doc {
                    g.preview(doc, layout)
                } else {
                    Preview {
                        candidate_node: g.candidate_node(),
                        valid: g.is_valid(),
                        ..Default::default()
                    }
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
            return Some(self.begin_port(doc, layout, pin, at));
        }
        self.selected = None;
        if node_connect::begin_node_connect(self, doc, layout, at).is_some() {
            return Some(vec![]);
        }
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
            Some(Gesture::Connect(g)) => g.update(doc, layout, at, &mut self.hint),
            Some(Gesture::ConnectNodes(g)) => g.update(doc, layout, at, &mut self.hint),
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
            Some(Gesture::Connect(g)) => g.release(doc),
            Some(Gesture::ConnectNodes(g)) => g.release(doc),
            None => vec![],
        }
    }

    fn begin_port(
        &mut self,
        doc: &Document,
        layout: &WireLayout,
        pin: &Endpoint,
        at: P,
    ) -> Vec<Cmd> {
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
        let Some(output) = doc.port(&fixed).map(|p| p.direction == Dir::Output) else {
            return vec![];
        };
        self.selected = replacing;
        self.gesture = Some(Gesture::Connect(node_connect::PortConnect::new(
            fixed, output, replacing, at,
        )));
        vec![]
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

#[cfg(test)]
mod node_connect_tests {
    use super::*;
    use crate::wires::node_connect::NodeConnect;
    use pg_model::{
        ActorId, AttrValue, Command, DEFAULT_EDGE_KIND, Decision, DocumentId, EventId, KindId,
        Policy, Principal, PrincipalKind, ResolvedCommand, Revision, Transaction, TransactionId,
        Transform2D,
    };

    fn doc_with_nodes() -> (Document, [NodeId; 3]) {
        let mut doc = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::Agent);
        principal
            .attributes
            .insert("role", AttrValue::Str("test".into()));
        doc.register_principal(principal);
        doc.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: pg_model::Attributes::new(),
            actor: pg_model::Attributes::new(),
            actions: vec![pg_model::Action::Create, pg_model::Action::Write],
        });
        let ids = [NodeId::new(), NodeId::new(), NodeId::new()];
        let tx = TransactionId::new();
        let mut commands = Vec::new();
        for (i, &id) in ids.iter().enumerate() {
            commands.push((
                ResolvedCommand::AddNode {
                    id,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: i as u8,
                    transform: Transform2D::at(i as f64 * 300., 0., 100., 60.),
                },
                vec![],
            ));
            // Built-in nodes opt out of ports with an explicit empty list.
            commands.push((ResolvedCommand::set_ports(id, vec![]), vec![]));
        }
        let commands = commands
            .into_iter()
            .enumerate()
            .map(|(i, (payload, reads))| {
                Command::new(
                    EventId::new(),
                    tx,
                    actor,
                    Revision::new(i as u64 + 1, actor),
                    reads,
                    payload,
                )
            })
            .collect();
        doc.commit(Transaction::new(tx, actor, commands)).unwrap();
        (doc, ids)
    }

    fn commit(doc: &mut Document, payload: ResolvedCommand) {
        let actor = ActorId::from_u128(1);
        let tx = TransactionId::new();
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(1000, actor),
                vec![],
                payload,
            )],
        ))
        .unwrap();
    }

    fn center(doc: &Document, id: NodeId) -> P {
        doc.spatial().bounds_of(id).unwrap().rect.center()
    }

    #[test]
    fn node_body_gesture_creates_default_edge_on_release() {
        let (doc, [a, b, _]) = doc_with_nodes();
        let layout = WireLayout::new(&doc, Fixed::ONE);
        assert!(layout.ports.is_empty());
        let mut wiring = Wiring::default();
        assert!(
            wiring
                .press(&doc, &layout, center(&doc, a), false, None)
                .is_some()
        );
        assert!(wiring.active());
        let target = center(&doc, b);
        wiring.update(&doc, &layout, target);
        let preview = wiring.preview_with_doc(Some(&doc), &layout);
        assert_eq!(preview.candidate_node, Some(b));
        assert!(preview.valid);
        assert_eq!(preview.points.len(), 49);
        let commands = wiring.release(&doc, &layout, target);
        assert!(!wiring.active());
        let [
            Cmd::AddEdge {
                kind,
                source,
                target: to,
                ..
            },
        ] = commands.as_slice()
        else {
            panic!("expected one AddEdge command, got {commands:?}");
        };
        assert_eq!(*kind, DEFAULT_EDGE_KIND);
        assert_eq!(*source, a);
        assert_eq!(*to, b);
    }

    #[test]
    fn node_gesture_rejects_self_and_duplicate_edges() {
        let (mut doc, [a, b, c]) = doc_with_nodes();
        commit(
            &mut doc,
            Cmd::AddEdge {
                id: EdgeId::new(),
                kind: DEFAULT_EDGE_KIND,
                source: a,
                target: b,
            },
        );
        let layout = WireLayout::new(&doc, Fixed::ONE);
        let mut wiring = Wiring::default();
        wiring.press(&doc, &layout, center(&doc, a), false, None);
        wiring.update(&doc, &layout, center(&doc, a));
        assert_eq!(wiring.hint, Some(WireHint::SelfConnection));
        assert!(wiring.release(&doc, &layout, center(&doc, a)).is_empty());
        assert_eq!(doc.edges().len(), 1);

        wiring.press(&doc, &layout, center(&doc, a), false, None);
        wiring.update(&doc, &layout, center(&doc, b));
        assert_eq!(wiring.hint, Some(WireHint::Duplicate));
        assert!(wiring.release(&doc, &layout, center(&doc, b)).is_empty());
        assert_eq!(doc.edges().len(), 1);

        // The reverse direction is a different edge (not applied to the test
        // document here; use the returned command to check it).
        wiring.press(&doc, &layout, center(&doc, b), false, None);
        wiring.update(&doc, &layout, center(&doc, a));
        assert_eq!(wiring.release(&doc, &layout, center(&doc, a)).len(), 1);

        // Still valid against the third node.
        wiring.press(&doc, &layout, center(&doc, a), false, None);
        wiring.update(&doc, &layout, center(&doc, c));
        let commands = wiring.release(&doc, &layout, center(&doc, c));
        assert_eq!(commands.len(), 1);
    }

    #[test]
    fn port_gesture_prefers_port_over_node_body() {
        let (mut doc, [a, b, _]) = doc_with_nodes();
        commit(
            &mut doc,
            Cmd::set_ports(
                a,
                vec![pg_model::Port::new(
                    "out",
                    pg_model::PortDirection::Output,
                    "*",
                )],
            ),
        );
        commit(
            &mut doc,
            Cmd::set_ports(
                b,
                vec![pg_model::Port::new(
                    "in",
                    pg_model::PortDirection::Input,
                    "*",
                )],
            ),
        );
        let layout = WireLayout::new(&doc, Fixed::ONE);
        let pin = Endpoint::new(a, "out");
        let mut wiring = Wiring::default();
        wiring.press(&doc, &layout, layout.ports[&pin], false, None);
        wiring.update(&doc, &layout, layout.ports[&Endpoint::new(b, "in")]);
        let preview = wiring.preview(&layout);
        assert_eq!(preview.candidate, Some(Endpoint::new(b, "in")));
        let commands = wiring.release(&doc, &layout, layout.ports[&Endpoint::new(b, "in")]);
        assert_eq!(commands.len(), 1);
        assert!(matches!(commands[0], Cmd::ConnectPorts { .. }));
    }

    #[test]
    fn node_at_prefers_smallest_visible_node_and_skips_groups() {
        let (mut doc, [a, _b, _c]) = doc_with_nodes();
        let group = NodeId::new();
        let inner = NodeId::new();
        let actor = ActorId::from_u128(1);
        let tx = TransactionId::new();
        let commands = vec![
            Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(2000, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: group,
                    kind: pg_model::GROUP_KIND,
                    parent: None,
                    position: 3,
                    transform: Transform2D::at(500., 0., 400., 300.),
                },
            ),
            Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(2001, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: inner,
                    kind: KindId::from_u128(1),
                    parent: Some(group),
                    position: 0,
                    transform: Transform2D::identity(),
                },
            ),
            Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(2002, actor),
                vec![],
                ResolvedCommand::ResizeNode {
                    id: inner,
                    transform: Transform2D::at(0., 0., 50., 30.),
                    mode: pg_model::SizeAdjust::Manual,
                },
            ),
        ];
        doc.commit(Transaction::new(tx, actor, commands)).unwrap();
        let layout = WireLayout::new(&doc, Fixed::ONE);
        let at = center(&doc, a);
        assert_eq!(layout.node_at(&doc, at), Some(a));
        let inside = center(&doc, group);
        assert_ne!(layout.node_at(&doc, inside), Some(group));
        assert_eq!(layout.node_at(&doc, center(&doc, inner)), Some(inner));
    }

    #[test]
    fn preview_with_doc_renders_node_candidate_and_legacy_preview_has_no_geometry() {
        let (doc, [a, b, _c]) = doc_with_nodes();
        let layout = WireLayout::new(&doc, Fixed::ONE);
        let mut gesture = NodeConnect::new(a, P::from_f64(0., 0.));
        gesture.update(&doc, &layout, center(&doc, b), &mut None);
        let wiring = Wiring {
            gesture: Some(Gesture::ConnectNodes(gesture)),
            ..Default::default()
        };
        let preview = wiring.preview_with_doc(Some(&doc), &layout);
        assert_eq!(preview.candidate_node, Some(b));
        assert!(preview.valid);
        assert_eq!(preview.points.len(), 49);

        // The legacy preview API cannot resolve node anchors, so callers that
        // paint node-to-node gestures must use `preview_with_doc`.
        let preview = wiring.preview(&layout);
        assert_eq!(preview.candidate_node, Some(b));
        assert!(preview.valid);
        assert!(preview.points.is_empty());
    }
}
