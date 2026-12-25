use super::{Branches, add, checked_bounds, movable_topic};
use pg_interaction::{Selection, ToolOutcome, tool};
use pg_model::{
    Action, ActorId, Document, DocumentId, NodeFlags, NodeId, Point2D, ResolvedCommand,
    SpatialIndex, TransactionId, Transform2D, Vector2D, collision::CollisionOptions,
};
use std::collections::BTreeSet;

/// Plans one local transaction including group fitting. Submit the returned
/// commands unchanged so fitting cannot introduce unchecked targets twice.
pub fn plan_shortcut_move(
    doc: &Document,
    selection: &Selection,
    actor: ActorId,
    delta: Vector2D,
    collision: CollisionOptions,
    layout: impl FnOnce() -> Document,
    read_only: impl Fn(NodeId) -> bool,
) -> ToolOutcome {
    if selection.is_empty() || delta == Vector2D::ZERO || actor != doc.local_actor() {
        return ToolOutcome::None;
    }
    let Some(principal) = doc.principals().get(&actor.get().as_u128()) else {
        return ToolOutcome::None;
    };
    let protected = |id| {
        doc.nodes().get(id).is_none_or(|node| {
            node.flags.contains(NodeFlags::LOCKED) || node.flags.contains(NodeFlags::HIDDEN)
        }) || read_only(id)
            || !doc.can(principal, Action::Write, id)
    };
    if selection
        .ids()
        .any(|id| !doc.is_node_visible(id) || protected(id))
    {
        return ToolOutcome::None;
    }
    let tree = Branches::read(doc);
    let topic = |id| tree.incoming.contains_key(&id) || tree.children.contains_key(&id);
    let tx = TransactionId::new();
    let mut sequence = doc.lamport();
    let outcome = if selection.ids().any(topic) {
        let layout = layout();
        if layout.id != doc.id || layout.state_version() != doc.state_version() {
            return ToolOutcome::None;
        }
        let Some(subtree) =
            SubtreeMove::from_roots(doc, selection.to_vec(), layout.spatial(), &tree)
        else {
            return ToolOutcome::None;
        };
        tool::move_commands(
            doc,
            subtree.translated(delta).into_iter(),
            actor,
            tx,
            &mut sequence,
        )
    } else {
        let moves = tool::shortcut_moves(doc, selection, delta, collision);
        if moves
            .iter()
            .any(|request| topic(request.node_id) || !doc.is_node_visible(request.node_id))
        {
            return ToolOutcome::None;
        }
        tool::plan_moves(doc, moves, actor, tx, &mut sequence)
    };
    let ToolOutcome::Commands(mut commands) = outcome else {
        return outcome;
    };
    pg_model::group::append_fit_commands(doc, &mut commands);
    for command in &mut commands {
        let (ResolvedCommand::SetTransform { id, .. } | ResolvedCommand::ResizeNode { id, .. }) =
            command.payload
        else {
            return ToolOutcome::None;
        };
        if protected(id)
            || doc.query_ancestors(id).into_iter().any(|parent| {
                protected(parent)
                    || !doc.is_node_visible(parent)
                    || doc.nodes().get(parent).is_none_or(pg_model::is_collapsed)
            })
            || doc
                .query_descendants(id)
                .into_iter()
                .any(|child| protected(child) || topic(child))
        {
            return ToolOutcome::None;
        }
        if command.reads.is_empty() {
            command.reads.push(pg_model::ReadSet::Node {
                id,
                version: doc.version_of(id),
            });
        }
    }
    ToolOutcome::Commands(commands)
}

/// A validated branch at the start of a move. Measured bounds constrain the
/// displacement, while the stored transforms retain the authored sizes.
#[derive(Debug, Clone)]
pub struct SubtreeMove {
    document: DocumentId,
    version: u64,
    originals: Vec<(NodeId, Transform2D)>,
    min: Point2D,
    max: Point2D,
}

impl SubtreeMove {
    /// Include the selected topic and all its descendants. A leaf is a valid
    /// subtree, but an isolated canvas node has no mind map relationship.
    pub fn new(doc: &Document, selected: NodeId, bounds: &SpatialIndex) -> Option<Self> {
        if !doc.is_node_visible(selected) {
            return None;
        }
        let tree = Branches::read(doc);
        if !tree.incoming.contains_key(&selected) && !tree.children.contains_key(&selected) {
            return None;
        }
        Self::from_roots(doc, vec![selected], bounds, &tree)
    }

    fn from_roots(
        doc: &Document,
        mut pending: Vec<NodeId>,
        bounds: &SpatialIndex,
        tree: &Branches,
    ) -> Option<Self> {
        for &id in &pending {
            tree.root(doc, id)?;
        }
        let mut originals = Vec::new();
        let mut min = doc.nodes().get(*pending.first()?)?.transform.position;
        let mut max = min;
        let mut visited = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            if tree.hidden_branches.contains(&id) {
                return None;
            }
            let transform = movable_topic(doc, id)?;
            min = min.min(transform.position);
            max = max.max(transform.position);
            for index in [doc.spatial(), bounds] {
                let rect = checked_bounds(index, id, transform.rotation)?;
                min = min.min(rect.min());
                max = max.max(rect.max());
            }
            originals.push((id, transform));
            pending.extend(tree.checked_children(id)?);
        }
        Some(Self {
            document: doc.id,
            version: doc.state_version(),
            originals,
            min,
            max,
        })
    }

    pub fn is_current(&self, doc: &Document) -> bool {
        self.document == doc.id && self.version == doc.state_version()
    }

    /// Always translate from the initial positions. A zero or unrepresentable
    /// displacement clears any prior preview and produces no edits.
    pub fn translated(&self, delta: Vector2D) -> Vec<(NodeId, Transform2D)> {
        if delta == Vector2D::ZERO
            || [self.min, self.max]
                .iter()
                .any(|p| add(p.x, delta.x).is_none() || add(p.y, delta.y).is_none())
        {
            return Vec::new();
        }
        self.originals
            .iter()
            .map(|&(id, mut transform)| {
                transform.position = transform.position + delta;
                (id, transform)
            })
            .collect()
    }
}
