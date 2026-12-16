use super::{Gesture, Preview, WireLayout, Wiring};
use crate::wire_path::{crosses, distance};
use pg_model::{Document, EdgeId, NodeFlags, NodeId, Point2D as P, Rect, ResolvedCommand as Cmd};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub(super) struct Slice {
    start: P,
    end: P,
    nodes: BTreeSet<NodeId>,
    edges: BTreeSet<EdgeId>,
}

impl Wiring {
    pub fn slicing(&self) -> bool {
        matches!(self.gesture, Some(Gesture::Slice(_)))
    }

    pub fn begin_slice(&mut self, doc: &Document, layout: &WireLayout, start: P) -> bool {
        if self.active()
            || crate::tool::hit_test(doc, start).is_some()
            || layout.port_at(start, false).is_some()
            || layout.edge_at(start).is_some()
        {
            return false;
        }
        self.hint = None;
        self.gesture = Some(Gesture::Slice(Slice {
            start,
            end: start,
            nodes: BTreeSet::new(),
            edges: BTreeSet::new(),
        }));
        true
    }
}

fn intersects(a: P, b: P, rect: Rect) -> bool {
    let (lo, hi) = (rect.min(), rect.max());
    let corners = [lo, P::new(hi.x, lo.y), hi, P::new(lo.x, hi.y), lo];
    rect.contains(a) || rect.contains(b) || corners.windows(2).any(|s| crosses(a, b, s[0], s[1]))
}

fn protected(doc: &Document, id: NodeId) -> bool {
    doc.nodes()
        .get(id)
        .is_none_or(|n| n.flags.contains(NodeFlags::HIDDEN) || n.flags.contains(NodeFlags::LOCKED))
}

fn can_cut(doc: &Document, id: NodeId) -> bool {
    !doc.is_branch_hidden(id)
        && !protected(doc, id)
        && !doc
            .query_ancestors(id)
            .into_iter()
            .any(|p| protected(doc, p))
}

impl Slice {
    pub(super) fn update(&mut self, doc: &Document, layout: &WireLayout, end: P) {
        self.nodes.clear();
        self.edges.clear();
        let start = self.start;
        if distance(start, end) * layout.scale < 5. {
            self.end = start;
            return;
        }
        self.end = end;
        let area = Rect::from_min_max(start.min(end), start.max(end));
        for id in doc.query_rect(area) {
            if doc
                .spatial()
                .bounds_of(id)
                .is_none_or(|b| !intersects(start, end, b.rect))
                || !can_cut(doc, id)
            {
                continue;
            }
            let children = doc.query_descendants(id);
            if !children
                .iter()
                .any(|&child| protected(doc, child) || doc.is_branch_hidden(child))
            {
                self.nodes.insert(id);
                self.nodes.extend(children);
            }
        }
        for (&id, path) in &layout.paths {
            let Some(edge) = doc.edges().get(id) else {
                continue;
            };
            if self.nodes.contains(&edge.source)
                || self.nodes.contains(&edge.target)
                || (path.windows(2).any(|s| crosses(start, end, s[0], s[1]))
                    && [edge.source, edge.target]
                        .into_iter()
                        .all(|n| can_cut(doc, n)))
            {
                self.edges.insert(id);
            }
        }
    }

    pub(super) fn preview(&self) -> Preview {
        Preview {
            points: vec![self.start, self.end],
            cut: self.edges.clone(),
            cut_nodes: self.nodes.clone(),
            cutting: true,
            ..Default::default()
        }
    }

    pub(super) fn commands(self, doc: &Document) -> Vec<Cmd> {
        let independent = self.edges.into_iter().filter(|&id| {
            doc.edges()
                .get(id)
                .is_some_and(|e| !self.nodes.contains(&e.source) && !self.nodes.contains(&e.target))
        });
        let roots = self.nodes.iter().copied().filter(|&id| {
            doc.nodes()
                .get(id)
                .and_then(|n| n.parent)
                .is_none_or(|p| !self.nodes.contains(&p))
        });
        independent
            .map(|id| Cmd::RemoveEdge { id })
            .chain(roots.map(|id| Cmd::RemoveNode { id }))
            .collect()
    }
}
