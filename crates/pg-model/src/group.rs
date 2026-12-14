//! Node grouping and container helpers.
//!
//! Groups are ordinary nodes of [`GROUP_KIND`]. Their `children` vector and
//! each child's `parent` link are the single source of truth; this module only
//! builds commands that preserve world positions when children are reparented.

use pg_geometry::{Fixed, Point2D, Rect, Size2D, Transform2D};
use serde::{Deserialize, Serialize};

use crate::{
    ActorId, Arena, AttrValue, Command, Document, EventId, KindId, Node, NodeFlags, NodeId,
    ResolvedCommand, Revision, TransactionId,
};

/// Stable node kind for a group container.
pub const GROUP_KIND: KindId = KindId::from_u128(6);

/// Padding placed around the members' bounding box when a group is created.
pub const PADDING_KEY: &str = "graphite.group.padding";
/// When true, the container resizes itself to fit its members.
pub const AUTO_FIT_KEY: &str = "graphite.group.auto_fit";
/// Optional display title stored on the container.
pub const TITLE_KEY: &str = "graphite.group.title";

pub const DEFAULT_PADDING: f64 = 24.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupError {
    EmptySelection,
    UnknownNode(NodeId),
    MissingGroup(NodeId),
    Cycle,
}

/// Everything needed to group a selection in one transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupPlan {
    pub group: NodeId,
    pub commands: Vec<Command>,
    pub selection: Vec<NodeId>,
}

/// Accumulated world-space center of a node (its transform position),
/// excluding ancestor size contributions.
fn world_center(id: NodeId, nodes: &Arena<Node>) -> Option<Point2D> {
    let target = nodes.get(id)?;
    let mut x = Fixed::ZERO;
    let mut y = Fixed::ZERO;
    let mut current = target.parent;
    let mut visited = std::collections::BTreeSet::new();
    while let Some(parent_id) = current {
        if !visited.insert(parent_id) {
            return None;
        }
        let parent = nodes.get(parent_id)?;
        x = x + parent.transform.position.x;
        y = y + parent.transform.position.y;
        current = parent.parent;
    }
    Some(Point2D::new(
        x + target.transform.position.x,
        y + target.transform.position.y,
    ))
}

pub fn visual_rect(id: NodeId, nodes: &Arena<Node>) -> Option<Rect> {
    let target = nodes.get(id)?;
    let center = world_center(id, nodes)?;
    let size = target.transform.size;
    Some(Rect::new(
        Point2D::new(
            center.x - size.width / Fixed::from_f64(2.0),
            center.y - size.height / Fixed::from_f64(2.0),
        ),
        size,
    ))
}

/// World-space rectangle including ancestor containers (used by picking).
pub fn world_rect(id: NodeId, nodes: &Arena<Node>) -> Option<Rect> {
    crate::compute_world_bounds(id, nodes).map(|bounds| bounds.rect)
}

pub fn is_group(node: &Node) -> bool {
    node.kind == GROUP_KIND
}

pub fn is_group_id(document: &Document, id: NodeId) -> bool {
    document.nodes().get(id).is_some_and(is_group)
}

/// Direct children of a group, sorted for deterministic command generation.
pub fn group_members(document: &Document, id: NodeId) -> Result<Vec<NodeId>, GroupError> {
    let node = document
        .nodes()
        .get(id)
        .ok_or(GroupError::MissingGroup(id))?;
    if !is_group(node) {
        return Err(GroupError::MissingGroup(id));
    }
    let mut members = node.children.clone();
    members.sort();
    Ok(members)
}

pub fn padding_of(node: &Node) -> f64 {
    node.attributes
        .get(PADDING_KEY)
        .and_then(AttrValue::as_int)
        .map(|value| value as f64)
        .unwrap_or(DEFAULT_PADDING)
}

pub fn auto_fit_of(node: &Node) -> bool {
    node.attributes
        .get(AUTO_FIT_KEY)
        .and_then(AttrValue::as_bool)
        .unwrap_or(true)
}

pub fn set_padding(attributes: &mut crate::Attributes, padding: f64) {
    attributes.insert(PADDING_KEY, AttrValue::Int(padding.round() as i64));
}

pub fn set_auto_fit(attributes: &mut crate::Attributes, enabled: bool) {
    attributes.insert(AUTO_FIT_KEY, AttrValue::Bool(enabled));
}

/// Build a single-transaction plan that groups `ids` into a new container.
///
/// Selected nodes must share a parent; this preserves their sibling order and
/// avoids ambiguous reparenting. Their world rects are captured first, then the
/// container is placed around them, then each member is reparented with a
/// parent-local transform that keeps it visually stationary.
pub fn plan_group(
    document: &Document,
    ids: &[NodeId],
    actor: ActorId,
    transaction: TransactionId,
) -> Result<GroupPlan, GroupError> {
    let mut ids: Vec<NodeId> = ids.to_vec();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Err(GroupError::EmptySelection);
    }
    let nodes = document.nodes();
    for &id in &ids {
        if !nodes.contains(id) {
            return Err(GroupError::UnknownNode(id));
        }
        if is_group_id(document, id) {
            return Err(GroupError::Cycle);
        }
    }
    let parent = nodes
        .get(ids[0])
        .ok_or(GroupError::UnknownNode(ids[0]))?
        .parent;
    if ids
        .iter()
        .any(|&id| nodes.get(id).and_then(|node| node.parent) != parent)
    {
        return Err(GroupError::Cycle);
    }

    let mut combined: Option<Rect> = None;
    let mut world_centers = Vec::with_capacity(ids.len());
    for &id in &ids {
        let rect = visual_rect(id, nodes).ok_or(GroupError::UnknownNode(id))?;
        combined = Some(match combined {
            Some(existing) => existing.union(rect),
            None => rect,
        });
        let center = world_center(id, nodes).ok_or(GroupError::UnknownNode(id))?;
        world_centers.push((id, center));
    }
    let combined = combined.ok_or(GroupError::EmptySelection)?;
    let padding = Fixed::from_f64(DEFAULT_PADDING);
    let parent_center = parent
        .and_then(|parent| world_center(parent, nodes))
        .unwrap_or(Point2D::ORIGIN);
    let parent_position = parent
        .and_then(|parent| nodes.get(parent))
        .map(|node| node.children.len() as u8)
        .unwrap_or(0);
    let group_size = Size2D::new(
        combined.size.width + padding * Fixed::from_f64(2.0),
        combined.size.height + padding * Fixed::from_f64(2.0),
    );
    // `position` is the center of a node (anchor 0.5). Group center is the
    // center of the members' bounding box, expressed in parent-local space.
    let group_transform = Transform2D {
        position: Point2D::new(
            combined.origin.x + combined.size.width / Fixed::from_f64(2.0),
            combined.origin.y + combined.size.height / Fixed::from_f64(2.0),
        ) - pg_geometry::Vector2D::new(parent_center.x, parent_center.y),
        size: group_size,
        ..Transform2D::default()
    };

    let group = NodeId::new();
    let mut commands = command(
        actor,
        transaction,
        0,
        GroupCommandKind::Create {
            group,
            parent,
            position: parent_position,
            transform: group_transform,
        },
    );
    for (index, (id, center)) in world_centers.iter().enumerate() {
        // Child positions are relative to the group's center.
        let local = Transform2D {
            position: Point2D::new(
                center.x - (combined.origin.x + combined.size.width / Fixed::from_f64(2.0)),
                center.y - (combined.origin.y + combined.size.height / Fixed::from_f64(2.0)),
            ),
            ..nodes
                .get(*id)
                .ok_or(GroupError::UnknownNode(*id))?
                .transform
        };
        commands.extend(command(
            actor,
            transaction,
            index as u64 + 1,
            GroupCommandKind::Reparent {
                id: *id,
                parent: Some(group),
                position: index as u8,
                transform: local,
            },
        ));
    }
    let mut selection = ids;
    selection.push(group);
    selection.sort();
    Ok(GroupPlan {
        group,
        commands,
        selection,
    })
}

/// Build a one-transaction plan that restores members to the group's parent
/// and removes the container. The group must have a parent (groups created by
/// [`plan_group`] always do).
pub fn plan_ungroup(
    document: &Document,
    group: NodeId,
    actor: ActorId,
    transaction: TransactionId,
) -> Result<Vec<Command>, GroupError> {
    let nodes = document.nodes();
    let group_node = nodes.get(group).ok_or(GroupError::MissingGroup(group))?;
    if !is_group(group_node) {
        return Err(GroupError::MissingGroup(group));
    }
    let parent = group_node.parent;
    let position = parent
        .and_then(|parent| nodes.get(parent))
        .and_then(|node| node.children.iter().position(|child| *child == group))
        .unwrap_or(0);
    let mut members = group_node.children.clone();
    members.sort();
    let parent_center = parent
        .and_then(|parent| world_center(parent, nodes))
        .unwrap_or(Point2D::ORIGIN);
    let mut commands = Vec::with_capacity(members.len() + 1);
    for (index, &id) in members.iter().enumerate() {
        let member_center = world_center(id, nodes).ok_or(GroupError::UnknownNode(id))?;
        let transform = nodes.get(id).ok_or(GroupError::UnknownNode(id))?.transform;
        // Members move from the group's local space into the grandparent's
        // local space. Subtract the grandparent's world center so positions
        // remain visually identical for nested groups too.
        let local = Transform2D {
            position: member_center - pg_geometry::Vector2D::new(parent_center.x, parent_center.y),
            ..transform
        };
        commands.extend(command(
            actor,
            transaction,
            index as u64,
            GroupCommandKind::Reparent {
                id,
                parent,
                position: (position + index) as u8,
                transform: local,
            },
        ));
    }
    commands.extend(command(
        actor,
        transaction,
        members.len() as u64,
        GroupCommandKind::Remove { id: group },
    ));
    Ok(commands)
}

/// Build an optional `ResizeNode` command that fits a container around its
/// members. Returns `None` when the group is missing, has no members, is not
/// in auto-fit mode, or already has the exact fitted transform.
pub fn fit_command(
    document: &Document,
    group: NodeId,
    actor: ActorId,
    transaction: TransactionId,
) -> Option<Command> {
    let nodes = document.nodes();
    let group_node = nodes.get(group)?;
    if !is_group(group_node) || !auto_fit_of(group_node) || group_node.children.is_empty() {
        return None;
    }
    let mut combined: Option<Rect> = None;
    for &child in &group_node.children {
        let rect = visual_rect(child, nodes)?;
        combined = Some(match combined {
            Some(existing) => existing.union(rect),
            None => rect,
        });
    }
    let combined = combined?;
    let padding = Fixed::from_f64(padding_of(group_node));
    let parent_center = group_node
        .parent
        .and_then(|parent| world_center(parent, nodes))
        .unwrap_or(Point2D::ORIGIN);
    let fitted = Transform2D {
        position: Point2D::new(
            combined.origin.x + combined.size.width / Fixed::from_f64(2.0),
            combined.origin.y + combined.size.height / Fixed::from_f64(2.0),
        ) - pg_geometry::Vector2D::new(parent_center.x, parent_center.y),
        size: Size2D::new(
            combined.size.width + padding * Fixed::from_f64(2.0),
            combined.size.height + padding * Fixed::from_f64(2.0),
        ),
        ..group_node.transform
    };
    if fitted == group_node.transform {
        return None;
    }
    command(
        actor,
        transaction,
        0,
        GroupCommandKind::Fit {
            id: group,
            transform: fitted,
        },
    )
    .into_iter()
    .next()
}

/// Ancestor group (nearest first) that participates in automatic fitting.
pub fn auto_fit_ancestor(document: &Document, mut id: NodeId) -> Option<NodeId> {
    while let Some(node) = document.nodes().get(id) {
        id = node.parent?;
        let parent = document.nodes().get(id)?;
        if is_group(parent) && auto_fit_of(parent) {
            return Some(id);
        }
    }
    None
}

enum GroupCommandKind {
    Create {
        group: NodeId,
        parent: Option<NodeId>,
        position: u8,
        transform: Transform2D,
    },
    Reparent {
        id: NodeId,
        parent: Option<NodeId>,
        position: u8,
        transform: Transform2D,
    },
    Remove {
        id: NodeId,
    },
    Fit {
        id: NodeId,
        transform: Transform2D,
    },
}

fn command(
    actor: ActorId,
    transaction: TransactionId,
    sequence: u64,
    kind: GroupCommandKind,
) -> Vec<Command> {
    let payloads: Vec<ResolvedCommand> = match kind {
        GroupCommandKind::Create {
            group,
            parent,
            position,
            transform,
        } => vec![ResolvedCommand::AddNode {
            id: group,
            kind: GROUP_KIND,
            parent,
            position,
            transform,
        }],
        GroupCommandKind::Reparent {
            id,
            parent,
            position,
            transform,
        } => vec![
            ResolvedCommand::SetParent {
                id,
                parent,
                position,
            },
            // `SetParent` only rewires the tree; the transform must be set
            // separately to keep the child visually stationary.
            ResolvedCommand::SetTransform { id, transform },
        ],
        GroupCommandKind::Remove { id } => vec![ResolvedCommand::RemoveNode { id }],
        GroupCommandKind::Fit { id, transform } => vec![ResolvedCommand::ResizeNode {
            id,
            transform,
            mode: crate::SizeAdjust::Manual,
        }],
    };
    payloads
        .into_iter()
        .enumerate()
        .map(|(index, payload)| {
            Command::new(
                EventId::new(),
                transaction,
                actor,
                Revision::new(sequence * 4 + index as u64, actor),
                vec![],
                payload,
            )
        })
        .collect()
}

/// True when the node is a collapsed container; descendants should be hidden.
pub fn is_collapsed(node: &Node) -> bool {
    is_group(node) && node.flags.contains(NodeFlags::COLLAPSED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AttrValue, Decision, DocumentId, Policy, Principal, PrincipalKind, Transaction};

    fn document() -> Document {
        let mut doc = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::User);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        doc.register_principal(principal);
        doc.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: crate::Attributes::new(),
            actor: crate::Attributes::new(),
            actions: vec![
                crate::Action::Create,
                crate::Action::Write,
                crate::Action::Delete,
            ],
        });
        doc
    }

    #[test]
    fn group_round_trip_preserves_world_positions() {
        let mut doc = document();
        let actor = ActorId::from_u128(1);
        let tx = TransactionId::from_u128(2);
        let a = NodeId::from_u128(10);
        let b = NodeId::from_u128(11);
        for (id, x) in [(a, 100.0), (b, 300.0)] {
            doc.commit(Transaction::new(
                tx,
                actor,
                vec![Command::new(
                    EventId::new(),
                    tx,
                    actor,
                    Revision::new(1, actor),
                    vec![],
                    ResolvedCommand::AddNode {
                        id,
                        kind: KindId::from_u128(1),
                        parent: None,
                        position: 0,
                        transform: Transform2D::at(x, 0.0, 100.0, 50.0),
                    },
                )],
            ))
            .unwrap();
        }
        let before = (
            visual_rect(a, doc.nodes()).unwrap(),
            visual_rect(b, doc.nodes()).unwrap(),
        );
        assert!(
            doc.nodes().contains(a),
            "node a missing: {:?}",
            doc.nodes().len()
        );
        let plan = plan_group(&doc, &[a, b], actor, tx).unwrap();
        doc.commit(Transaction::new(tx, actor, plan.commands.clone()))
            .unwrap();
        assert_eq!(visual_rect(a, doc.nodes()).unwrap(), before.0);
        assert_eq!(visual_rect(b, doc.nodes()).unwrap(), before.1);
        assert_eq!(group_members(&doc, plan.group).unwrap(), vec![a, b]);

        let commands = plan_ungroup(&doc, plan.group, actor, tx).unwrap();
        doc.commit(Transaction::new(tx, actor, commands)).unwrap();
        assert!(!doc.nodes().contains(plan.group));
        assert_eq!(visual_rect(a, doc.nodes()).unwrap(), before.0);
        assert_eq!(visual_rect(b, doc.nodes()).unwrap(), before.1);
    }

    #[test]
    fn grouping_rejects_empty_selection() {
        assert_eq!(
            plan_group(
                &document(),
                &[],
                ActorId::from_u128(1),
                TransactionId::from_u128(1)
            ),
            Err(GroupError::EmptySelection)
        );
    }
}
