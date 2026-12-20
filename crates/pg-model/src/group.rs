//! Node grouping and container helpers.
//!
//! Groups are ordinary nodes of [`GROUP_KIND`]. Their `children` vector and
//! each child's `parent` link are the single source of truth; this module only
//! builds commands that preserve world positions when children are reparented.

use std::collections::{BTreeMap, BTreeSet};

use pg_geometry::{Fixed, Point2D, Rect, Transform2D};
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

impl std::fmt::Display for GroupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptySelection => write!(f, "group selection is empty"),
            Self::UnknownNode(id) => write!(f, "unknown node: {id}"),
            Self::MissingGroup(id) => write!(f, "missing group: {id}"),
            Self::Cycle => write!(f, "grouping would create a cycle"),
        }
    }
}

impl std::error::Error for GroupError {}

impl pg_error::StructuredError for GroupError {
    fn code(&self) -> pg_error::ErrorCode {
        match self {
            Self::EmptySelection => pg_error::ErrorCode::RequiredInput,
            Self::UnknownNode(_) | Self::MissingGroup(_) => pg_error::ErrorCode::UnknownNode,
            Self::Cycle => pg_error::ErrorCode::CommandRejected,
        }
    }

    fn fields(&self) -> std::collections::BTreeMap<String, String> {
        let mut fields = std::collections::BTreeMap::new();
        match self {
            Self::UnknownNode(id) | Self::MissingGroup(id) => {
                fields.insert("node_id".into(), id.to_string());
            }
            Self::EmptySelection | Self::Cycle => {}
        }
        fields
    }
}

impl From<GroupError> for pg_error::AppError {
    fn from(error: GroupError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

/// Everything needed to group a selection in one transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupPlan {
    pub group: NodeId,
    pub commands: Vec<Command>,
    pub selection: Vec<NodeId>,
}

/// Use the same world-space footprint as rendering, picking and wiring.
pub fn visual_rect(id: NodeId, nodes: &Arena<Node>) -> Option<Rect> {
    world_rect(id, nodes)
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
/// Members share a parent, so their transforms already use the same origin.
/// Subtracting the new group's origin keeps them stationary after reparenting.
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

    let members = ids
        .iter()
        .map(|&id| {
            let transform = nodes.get(id).ok_or(GroupError::UnknownNode(id))?.transform;
            Ok((id, transform))
        })
        .collect::<Result<Vec<_>, GroupError>>()?;
    let bounds = members
        .iter()
        .map(|(_, t)| Rect::new(t.position, t.size))
        .reduce(Rect::union)
        .ok_or(GroupError::EmptySelection)?
        .inflate(Fixed::from_f64(DEFAULT_PADDING));
    let parent_position = parent
        .and_then(|parent| nodes.get(parent))
        .map(|node| node.children.len() as u8)
        .unwrap_or(0);
    let group_transform = Transform2D {
        position: bounds.origin,
        size: bounds.size,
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
    let offset = Point2D::ORIGIN.vector_to(bounds.origin);
    for (index, (id, transform)) in members.into_iter().enumerate() {
        let local = Transform2D {
            position: transform.position - offset,
            ..transform
        };
        commands.extend(command(
            actor,
            transaction,
            index as u64 + 1,
            GroupCommandKind::Reparent {
                id,
                parent: Some(group),
                position: index as u8,
                transform: local,
            },
        ));
    }
    Ok(GroupPlan {
        group,
        commands,
        selection: vec![group],
    })
}

/// Build a one-transaction plan that restores members to the group's parent
/// and removes the container, including when the group is a root.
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
    let offset = Point2D::ORIGIN.vector_to(group_node.transform.position);
    let mut commands = Vec::with_capacity(members.len() + 1);
    for (index, &id) in members.iter().enumerate() {
        let transform = nodes.get(id).ok_or(GroupError::UnknownNode(id))?.transform;
        let local = Transform2D {
            position: transform.position + offset,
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
    let fitted = fitted_transform(nodes.get(group)?, |id| Some(nodes.get(id)?.transform))?;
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

fn fitted_transform(
    group: &Node,
    transform: impl Fn(NodeId) -> Option<Transform2D>,
) -> Option<Transform2D> {
    if !is_group(group) || !auto_fit_of(group) {
        return None;
    }
    let mut combined: Option<Rect> = None;
    for &child in &group.children {
        let t = transform(child)?;
        let rect = Rect::new(t.position, t.size);
        combined = Some(combined.map_or(rect, |existing| existing.union(rect)));
    }
    let bounds = combined?.inflate(Fixed::from_f64(padding_of(group)));
    let fitted = Transform2D {
        position: group.transform.position + Point2D::ORIGIN.vector_to(bounds.origin),
        size: bounds.size,
        ..group.transform
    };
    (fitted != group.transform).then_some(fitted)
}

/// Fit the parents of moved nodes in the same undo unit. When the top or left
/// edge changes, compensate child offsets so siblings stay at their world positions.
pub fn append_fit_commands(document: &Document, commands: &mut Vec<Command>) {
    let Some(first) = commands.first() else {
        return;
    };
    let (actor, transaction) = (first.actor, first.transaction);
    let nodes = document.nodes();
    let mut moves = BTreeMap::new();
    let mut groups = BTreeSet::new();
    for cmd in commands.iter() {
        match cmd.payload {
            // Reparent plans already place the members in their new space.
            ResolvedCommand::SetParent { .. } => return,
            ResolvedCommand::SetTransform { id, transform }
            | ResolvedCommand::ResizeNode { id, transform, .. } => {
                if let Some(parent) = nodes.get(id).and_then(|node| node.parent) {
                    groups.insert(parent);
                    moves.insert(id, transform);
                }
            }
            _ => {}
        }
    }
    let projected = |id| {
        moves
            .get(&id)
            .copied()
            .or_else(|| nodes.get(id).map(|n| n.transform))
    };
    let mut push = |payload| {
        let revision = Revision::new(document.lamport() + commands.len() as u64 + 1, actor);
        commands.push(Command::new(
            EventId::new(),
            transaction,
            actor,
            revision,
            vec![],
            payload,
        ));
    };
    for id in groups {
        let Some(group) = nodes.get(id) else { continue };
        let Some(transform) = fitted_transform(group, projected) else {
            continue;
        };
        push(ResolvedCommand::ResizeNode {
            id,
            transform,
            mode: crate::SizeAdjust::Manual,
        });
        let delta = transform.position.vector_to(group.transform.position);
        if delta != pg_geometry::Vector2D::ZERO {
            for &child in &group.children {
                if let Some(mut transform) = projected(child) {
                    transform.position = transform.position + delta;
                    push(ResolvedCommand::SetTransform {
                        id: child,
                        transform,
                    });
                }
            }
        }
    }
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
        } => vec![
            ResolvedCommand::AddNode {
                id: group,
                kind: GROUP_KIND,
                parent,
                position,
                transform,
            },
            ResolvedCommand::ResizeNode {
                id: group,
                transform,
                mode: crate::SizeAdjust::Manual,
            },
            ResolvedCommand::set_ports(group, Vec::new()),
        ],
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
