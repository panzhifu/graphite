//! Resolve a selection against measured world bounds, keeping authored transforms.

use crate::{Arrangement, Selection};
use pg_geometry::{Fixed, Rect, Transform2D, Vector2D};
use pg_model::{
    Action, ActorId, Document, Node, NodeFlags, NodeId, PluginRegistry, RenderDescriptor,
    ResolvedCommand, build_render_tree, is_collapsed, is_group,
};
use std::collections::{BTreeMap, BTreeSet};

const GAP: f64 = 24.;

fn editable(node: &Node) -> bool {
    !node.flags.contains(NodeFlags::HIDDEN) && !node.flags.contains(NodeFlags::LOCKED)
}

impl Selection {
    fn movable_roots(&self, doc: &Document, actor: ActorId) -> impl Iterator<Item = NodeId> {
        let principal = doc.principals().get(&actor.get().as_u128());
        self.ids().filter(move |&id| {
            doc.nodes().get(id).is_some_and(editable)
                && doc.query_ancestors(id).into_iter().all(|parent| {
                    !self.contains(parent)
                        && doc.nodes().get(parent).is_some_and(|node| {
                            is_group(node) && editable(node) && !is_collapsed(node)
                        })
                })
                && principal.is_some_and(|p| doc.can(p, Action::Write, id))
        })
    }

    /// Cheap toolbar check. A rendered footprint is also required at execution.
    pub fn can_arrange(&self, doc: &Document, actor: ActorId) -> bool {
        self.movable_roots(doc, actor).nth(1).is_some()
    }

    /// The host supplies its current measured layout, without drag previews.
    /// Apply these moves together, without collision pushes or fitting parents.
    pub fn arrange(
        &self,
        doc: &Document,
        layout: &Document,
        plugins: &PluginRegistry,
        actor: ActorId,
        mode: Arrangement,
    ) -> Vec<ResolvedCommand> {
        if self.len() < 2 || doc.id != layout.id || doc.state_version() != layout.state_version() {
            return Vec::new();
        }
        let tree = build_render_tree(layout, plugins);
        let bounds: BTreeMap<NodeId, Rect> = tree
            .visible()
            .filter(|node| !matches!(node.descriptor, RenderDescriptor::Hidden))
            .filter(|node| !node.world_bounds.size.is_empty())
            .map(|node| (node.id, node.world_bounds))
            .collect();

        // A measured child can protrude beyond its group's stored frame.
        let items = self
            .movable_roots(doc, actor)
            .filter_map(|id| {
                let node = doc.nodes().get(id)?;
                let mut rect = *bounds.get(&id)?;
                if is_group(node) {
                    for child in doc.query_descendants(id) {
                        if let Some(&child_rect) = bounds.get(&child) {
                            rect = rect.union(child_rect);
                        }
                    }
                }
                Some((id, node.transform, rect))
            })
            .collect();
        plan(items, mode, |cmd| {
            plugins.validate(actor, Action::Write, cmd).is_ok()
        })
    }
}

fn plan(
    mut items: Vec<(NodeId, Transform2D, Rect)>,
    mode: Arrangement,
    allowed: impl Fn(&ResolvedCommand) -> bool,
) -> Vec<ResolvedCommand> {
    while items.len() >= 2 {
        let rects: Vec<_> = items.iter().map(|&(_, _, rect)| rect).collect();
        let offsets = mode.offsets(&rects, Fixed::from_f64(GAP));
        let mut blocked = BTreeSet::new();
        let mut moves = Vec::new();
        for (&(id, mut transform, _), delta) in items.iter().zip(offsets) {
            transform.position = transform.position + delta;
            let cmd = ResolvedCommand::SetTransform { id, transform };
            if !allowed(&cmd) {
                blocked.insert(id);
            } else if delta != Vector2D::ZERO {
                moves.push(cmd);
            }
        }
        if blocked.is_empty() {
            return moves;
        }
        // Plugins can reject specific destinations. Reflow from the original
        // positions so rejected nodes never reserve a cell or define the origin.
        items.retain(|(id, _, _)| !blocked.contains(id));
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_rejections_leave_no_empty_slots_or_spurious_moves() {
        let item = |id, x| {
            let t = Transform2D::at(x, 0., 50., 60.);
            (NodeId::from_u128(id), t, Rect::new(t.position, t.size))
        };
        let allowed = |cmd: &ResolvedCommand| {
            let ResolvedCommand::SetTransform { id, .. } = cmd else {
                panic!("expected a move")
            };
            *id != NodeId::from_u128(2)
        };
        let a = item(1, 0.);
        let blocked = item(2, 1000.);
        let c = item(3, 1500.);
        let moves = plan(vec![a, blocked, c], Arrangement::Row, allowed);
        let placed = item(3, 74.);
        assert_eq!(
            moves,
            [ResolvedCommand::SetTransform {
                id: c.0,
                transform: placed.1
            }]
        );
        assert!(plan(vec![a, blocked, placed], Arrangement::Row, allowed).is_empty());
        assert!(plan(vec![blocked, c], Arrangement::Row, allowed).is_empty());
    }
}
