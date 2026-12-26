//! Clipboard payload and copy/paste command builders.
//!
//! The typed payload is GUI-free: `pg-app` wraps its JSON form in the system
//! clipboard. A paste creates one transaction so it is a single undo unit.

use std::collections::{BTreeMap, BTreeSet};

use pg_error::{AppError, AppResult, ErrorCode};
use pg_geometry::{Point2D, Rect, Vector2D};
use serde::{Deserialize, Serialize};

use crate::{
    ActorId, Attributes, Command, ComponentId, Document, DocumentId, EdgeId, EventId, KindId,
    NodeId, ResolvedCommand, Revision, TextBuffer, TransactionId, Transform2D,
    compute_world_bounds, descendants,
};

pub const CLIPBOARD_KIND: &str = "graphite-clipboard-v1";
pub const CLIPBOARD_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardComponent {
    pub id: ComponentId,
    pub values: Attributes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardNode {
    pub id: NodeId,
    pub kind: KindId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub transform: Transform2D,
    pub flags: u32,
    pub size_adjust: crate::SizeAdjust,
    #[serde(default)]
    pub content: crate::NodeContent,
    #[serde(default)]
    pub tags: Vec<crate::NodeTag>,
    pub attributes: Attributes,
    pub components: Vec<ClipboardComponent>,
    /// `None` means no text buffer; `Some("")` means an empty buffer.
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEdge {
    pub id: EdgeId,
    pub kind: KindId,
    pub source: NodeId,
    pub target: NodeId,
    pub attributes: Attributes,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipboardPayload {
    pub kind: String,
    pub version: u32,
    pub source_document: DocumentId,
    pub nodes: Vec<ClipboardNode>,
    pub edges: Vec<ClipboardEdge>,
    pub root_ids: Vec<NodeId>,
    /// World-space bounds at copy time, used for centered paste.
    pub bounds: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardError {
    Empty,
    WrongKind(String),
    UnsupportedVersion(u32),
    Malformed(String),
}

impl std::fmt::Display for ClipboardError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(formatter, "clipboard is empty"),
            Self::WrongKind(kind) => write!(formatter, "unsupported clipboard kind: {kind}"),
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported clipboard version: {version}")
            }
            Self::Malformed(reason) => write!(formatter, "malformed clipboard: {reason}"),
        }
    }
}

impl std::error::Error for ClipboardError {}

impl pg_error::StructuredError for ClipboardError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::UnsupportedVersion(_) => ErrorCode::ProjectVersionUnsupported,
            _ => ErrorCode::InvalidArgument,
        }
    }

    fn fields(&self) -> std::collections::BTreeMap<String, String> {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("reason".into(), self.to_string());
        fields
    }
}

impl From<ClipboardError> for pg_error::AppError {
    fn from(error: ClipboardError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

impl ClipboardPayload {
    pub fn to_system_json(&self) -> AppResult<String> {
        serde_json::to_string(self).map_err(|error| {
            AppError::operation_failed("failed to serialize clipboard payload").with_source(error)
        })
    }

    /// Parse an external JSON string. Unknown extra fields are tolerated for
    /// forward compatibility; kind and version are strictly checked here.
    pub fn parse_system_json(input: &str) -> Result<Self, ClipboardError> {
        if input.trim().is_empty() {
            return Err(ClipboardError::Empty);
        }
        let payload: Self = serde_json::from_str(input)
            .map_err(|error| ClipboardError::Malformed(error.to_string()))?;
        validate(&payload)?;
        Ok(payload)
    }
}

fn validate(payload: &ClipboardPayload) -> Result<(), ClipboardError> {
    if payload.kind != CLIPBOARD_KIND {
        return Err(ClipboardError::WrongKind(payload.kind.clone()));
    }
    if payload.version != CLIPBOARD_VERSION {
        return Err(ClipboardError::UnsupportedVersion(payload.version));
    }
    if payload.nodes.is_empty() {
        return Err(ClipboardError::Malformed("no nodes".into()));
    }
    let ids: BTreeSet<NodeId> = payload.nodes.iter().map(|node| node.id).collect();
    if ids.len() != payload.nodes.len() {
        return Err(ClipboardError::Malformed("duplicate node ids".into()));
    }
    if payload.root_ids.is_empty() || payload.root_ids.iter().any(|id| !ids.contains(id)) {
        return Err(ClipboardError::Malformed("invalid root ids".into()));
    }
    let mut parents = BTreeMap::new();
    let mut roots = BTreeSet::new();
    for node in &payload.nodes {
        if node.children.len() > usize::from(u8::MAX) + 1 {
            return Err(ClipboardError::Malformed(
                "child position exceeds command range".into(),
            ));
        }
        if node.parent.is_none() {
            roots.insert(node.id);
        }
        if parents.get(&node.id).copied() != node.parent {
            return Err(ClipboardError::Malformed(
                "invalid parent or node order".into(),
            ));
        }
        for child in &node.children {
            if !ids.contains(child)
                || parents.insert(*child, node.id).is_some()
                || roots.contains(child)
            {
                return Err(ClipboardError::Malformed("invalid child reference".into()));
            }
        }
        let components: BTreeSet<_> = node.components.iter().map(|c| c.id).collect();
        if components.len() != node.components.len() {
            return Err(ClipboardError::Malformed("duplicate component".into()));
        }
    }
    if roots.len() != payload.root_ids.len() || roots != payload.root_ids.iter().copied().collect()
    {
        return Err(ClipboardError::Malformed("inconsistent roots".into()));
    }
    let edge_ids: BTreeSet<EdgeId> = payload.edges.iter().map(|edge| edge.id).collect();
    if edge_ids.len() != payload.edges.len() {
        return Err(ClipboardError::Malformed("duplicate edge ids".into()));
    }
    if payload
        .edges
        .iter()
        .any(|edge| !ids.contains(&edge.source) || !ids.contains(&edge.target))
    {
        return Err(ClipboardError::Malformed("dangling edge endpoint".into()));
    }
    Ok(())
}

/// Capture the selected nodes, their descendants, and internal edges.
pub fn copy_graph(
    document: &Document,
    selection: &[NodeId],
) -> Result<ClipboardPayload, ClipboardError> {
    if selection.is_empty() {
        return Err(ClipboardError::Empty);
    }
    let mut included = BTreeSet::new();
    for id in selection {
        if document.nodes().get(*id).is_none() {
            continue;
        }
        included.insert(*id);
        for descendant in descendants(*id, document.nodes()) {
            included.insert(descendant);
        }
    }
    if included.is_empty() {
        return Err(ClipboardError::Empty);
    }
    if included
        .iter()
        .any(|id| document.components().has_unregistered_component(*id))
    {
        return Err(ClipboardError::Malformed(
            "source component schema missing".into(),
        ));
    }
    let root_ids: Vec<NodeId> = included
        .iter()
        .copied()
        .filter(|id| {
            document
                .nodes()
                .get(*id)
                .and_then(|node| node.parent)
                .is_none_or(|parent| !included.contains(&parent))
        })
        .collect();

    let mut nodes = Vec::new();
    for root in &root_ids {
        collect_preorder(document, *root, &included, &mut nodes);
    }
    let edges: Vec<ClipboardEdge> = document
        .edges()
        .iter()
        .filter_map(|(key, edge)| {
            let edge_id = EdgeId::from_u128(*key);
            if included.contains(&edge.source) && included.contains(&edge.target) {
                Some(ClipboardEdge {
                    id: edge_id,
                    kind: edge.kind,
                    source: edge.source,
                    target: edge.target,
                    attributes: edge.attributes.clone(),
                })
            } else {
                None
            }
        })
        .collect();

    let mut bounds = Rect::ZERO;
    let mut has_bounds = false;
    for root in &root_ids {
        if let Some(world) = compute_world_bounds(*root, document.nodes()) {
            bounds = if has_bounds {
                bounds.union(world.rect)
            } else {
                world.rect
            };
            has_bounds = true;
        }
    }

    if document.edges().iter().any(|(_, edge)| {
        included.contains(&edge.source)
            && included.contains(&edge.target)
            && edge.flags != crate::EdgeFlags::NONE
    }) {
        return Err(ClipboardError::Malformed("unsupported edge flags".into()));
    }
    let payload = ClipboardPayload {
        kind: CLIPBOARD_KIND.into(),
        version: CLIPBOARD_VERSION,
        source_document: document.id,
        nodes,
        edges,
        root_ids,
        bounds,
    };
    validate(&payload)?;
    Ok(payload)
}

fn collect_preorder(
    document: &Document,
    id: NodeId,
    included: &BTreeSet<NodeId>,
    output: &mut Vec<ClipboardNode>,
) {
    let Some(node) = document.nodes().get(id) else {
        return;
    };
    let components = document
        .components()
        .components_for_node(id)
        .into_iter()
        .map(|(schema, values)| ClipboardComponent {
            id: schema.id,
            values,
        })
        .collect();
    let text = document
        .text_buffer(id)
        .map(|buffer| buffer.chars().into_iter().collect::<String>());
    output.push(ClipboardNode {
        id,
        kind: node.kind,
        parent: node.parent.filter(|parent| included.contains(parent)),
        children: node
            .children
            .iter()
            .copied()
            .filter(|child| included.contains(child))
            .collect(),
        transform: node.transform,
        flags: node.flags.bits(),
        size_adjust: node.size_adjust,
        content: node.content.clone(),
        tags: node.tags.clone(),
        attributes: node.attributes.clone(),
        components,
        text,
    });
    for child in &node.children {
        if included.contains(child) {
            collect_preorder(document, *child, included, output);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteParams {
    pub target_center: Point2D,
    pub actor: ActorId,
    pub transaction: TransactionId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PastePlan {
    pub commands: Vec<Command>,
    pub new_root_ids: Vec<NodeId>,
    /// Corresponds one-to-one to ClipboardPayload::nodes in payload order.
    pub new_node_ids: Vec<NodeId>,
    pub skipped_components: usize,
}

/// Build all commands for one centered paste. `sequence` is incremented per
/// command, matching the app's existing command construction.
pub fn paste_commands(
    payload: &ClipboardPayload,
    document: &Document,
    params: &PasteParams,
    sequence: &mut u64,
) -> Result<PastePlan, ClipboardError> {
    validate(payload)?;
    for node in &payload.nodes {
        for component in &node.components {
            document
                .components()
                .validate_values(component.id, &component.values)
                .map_err(|_| {
                    ClipboardError::Malformed("missing or incompatible component schema".into())
                })?;
        }
    }
    let mut next = *sequence;
    let plan = build_paste(payload, document, params, &mut next)?;
    *sequence = next;
    Ok(plan)
}

fn build_paste(
    payload: &ClipboardPayload,
    document: &Document,
    params: &PasteParams,
    sequence: &mut u64,
) -> Result<PastePlan, ClipboardError> {
    let mut node_map = BTreeMap::new();
    for node in &payload.nodes {
        node_map.insert(node.id, NodeId::new());
    }
    let mut edge_map = BTreeMap::new();
    for edge in &payload.edges {
        edge_map.insert(edge.id, EdgeId::new());
    }
    let delta: Vector2D = payload.bounds.center().vector_to(params.target_center);

    let mut commands = Vec::new();
    let mut push = |payload: ResolvedCommand, sequence: &mut u64| {
        *sequence += 1;
        commands.push(Command::new(
            EventId::new(),
            params.transaction,
            params.actor,
            Revision::new(*sequence, params.actor),
            vec![],
            payload,
        ));
    };

    // Parents before children: the payload nodes were captured pre-order.
    for node in &payload.nodes {
        let new_id = node_map[&node.id];
        let parent = node.parent.map(|old| node_map[&old]);
        let mut transform = node.transform;
        if node.parent.is_none() {
            transform.position = transform.position.translate(delta);
        }
        let position = node
            .parent
            .and_then(|old_parent| {
                payload
                    .nodes
                    .iter()
                    .find(|candidate| candidate.id == old_parent)
                    .and_then(|parent_node| {
                        parent_node
                            .children
                            .iter()
                            .position(|child| *child == node.id)
                    })
            })
            .unwrap_or(0) as u8;
        push(
            ResolvedCommand::AddNode {
                id: new_id,
                kind: node.kind,
                parent,
                position,
                transform,
            },
            sequence,
        );
        if node.content != crate::NodeContent::default() {
            push(
                ResolvedCommand::SetNodeContent {
                    id: new_id,
                    content: node.content.clone(),
                    expected_version: 0,
                },
                sequence,
            );
        }
        if !node.tags.is_empty() {
            push(
                ResolvedCommand::SetNodeTags {
                    id: new_id,
                    tags: node.tags.clone(),
                },
                sequence,
            );
        }
        if node.flags != 0 {
            push(
                ResolvedCommand::SetNodeFlag {
                    id: new_id,
                    flag: node.flags,
                    enabled: true,
                },
                sequence,
            );
        }
        if node.size_adjust == crate::SizeAdjust::Manual {
            push(
                ResolvedCommand::ResizeNode {
                    id: new_id,
                    transform,
                    mode: node.size_adjust,
                },
                sequence,
            );
        }
    }
    for node in &payload.nodes {
        let new_id = node_map[&node.id];
        for (key, value) in node.attributes.iter() {
            push(
                ResolvedCommand::SetAttribute {
                    target: crate::AttributeTarget::Node(new_id),
                    key: key.to_string(),
                    value: value.clone(),
                },
                sequence,
            );
        }
    }
    for node in &payload.nodes {
        let new_id = node_map[&node.id];
        for component in &node.components {
            push(
                ResolvedCommand::SetComponent {
                    node: new_id,
                    component: component.id,
                    values: component.values.clone(),
                },
                sequence,
            );
        }
    }
    let mut lamport = document.lamport().saturating_add(1);
    for node in &payload.nodes {
        let Some(text) = &node.text else {
            continue;
        };
        let mut buffer = TextBuffer::new();
        let revision = Revision::new(lamport, params.actor);
        let ops = buffer.insert_ops(text, None, revision);
        lamport = lamport.saturating_add(ops.len() as u64).saturating_add(1);
        push(
            ResolvedCommand::EditText {
                node: node_map[&node.id],
                ops,
            },
            sequence,
        );
    }
    for edge in &payload.edges {
        let new_id = edge_map[&edge.id];
        let source = node_map[&edge.source];
        let target = node_map[&edge.target];
        let command = match edge.attributes.get(crate::ports::ENDPOINTS) {
            Some(crate::AttrValue::PortPair(pair)) => ResolvedCommand::ConnectPorts {
                id: new_id,
                kind: edge.kind,
                connection: crate::Connection {
                    source: crate::Endpoint::new(source, &pair.source),
                    target: crate::Endpoint::new(target, &pair.target),
                },
            },
            None => ResolvedCommand::AddEdge {
                id: new_id,
                kind: edge.kind,
                source,
                target,
            },
            _ => return Err(ClipboardError::Malformed("invalid port pair".into())),
        };
        push(command, sequence);
        for (key, value) in edge.attributes.iter() {
            if key == crate::ports::ENDPOINTS {
                continue;
            }
            push(
                ResolvedCommand::SetAttribute {
                    target: crate::AttributeTarget::Edge(new_id),
                    key: key.to_string(),
                    value: value.clone(),
                },
                sequence,
            );
        }
    }

    Ok(PastePlan {
        commands,
        new_root_ids: payload.root_ids.iter().map(|id| node_map[id]).collect(),
        new_node_ids: payload
            .nodes
            .iter()
            .map(|node| node_map[&node.id])
            .collect(),
        skipped_components: 0,
    })
}

/// Delete only the top level of the selection closure. `RemoveNode` cascades,
/// so emitting commands for descendants would abort the transaction.
pub fn delete_commands(
    document: &Document,
    selection: &[NodeId],
    actor: ActorId,
    transaction: TransactionId,
) -> Vec<Command> {
    let mut included = BTreeSet::new();
    for id in selection {
        if document.nodes().get(*id).is_some() {
            included.insert(*id);
            for descendant in descendants(*id, document.nodes()) {
                included.insert(descendant);
            }
        }
    }
    let mut sequence = 0u64;
    included
        .iter()
        .copied()
        .filter(|id| {
            document
                .nodes()
                .get(*id)
                .and_then(|node| node.parent)
                .is_none_or(|parent| !included.contains(&parent))
        })
        .map(|id| {
            sequence += 1;
            Command::new(
                EventId::new(),
                transaction,
                actor,
                Revision::new(sequence, actor),
                vec![],
                ResolvedCommand::RemoveNode { id },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, AttrValue, Attributes, ComponentSchema, Decision, FieldDef, FieldType, Policy,
        Principal, PrincipalKind,
    };

    fn doc_with_nodes() -> (Document, NodeId, NodeId, ComponentId) {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::User);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write, Action::Delete],
        });
        let component = ComponentId::from_u128(9);
        let _ = document.components_mut().register(ComponentSchema {
            id: component,
            kind: KindId::from_u128(1),
            version: 1,
            fields: vec![FieldDef {
                name: "label".into(),
                field_type: FieldType::Str,
                required: false,
            }],
        });
        let a = NodeId::new();
        let b = NodeId::new();
        let tx = TransactionId::new();
        let commands = vec![
            Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(1, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: a,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
                },
            ),
            Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(2, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: b,
                    kind: KindId::from_u128(1),
                    parent: Some(a),
                    position: 0,
                    transform: Transform2D::at(2.0, 2.0, 4.0, 4.0),
                },
            ),
        ];
        document
            .commit(crate::Transaction::new(tx, actor, commands))
            .unwrap();
        (document, a, b, component)
    }

    #[test]
    fn copy_paste_round_trip_recreates_ids_and_keeps_structure() {
        let (document, parent, child, _) = doc_with_nodes();
        let payload = copy_graph(&document, &[parent]).unwrap();
        assert_eq!(payload.nodes.len(), 2);
        assert_eq!(payload.root_ids, vec![parent]);

        let params = PasteParams {
            target_center: Point2D::from_f64(100.0, 100.0),
            actor: ActorId::from_u128(1),
            transaction: TransactionId::new(),
        };
        let plan = paste_commands(&payload, &document, &params, &mut 0).unwrap();
        assert_eq!(plan.commands.len(), 2);
        assert!(
            plan.new_root_ids
                .iter()
                .all(|id| *id != parent && *id != child)
        );
        let tx = crate::Transaction::new(params.transaction, params.actor, plan.commands);
        let mut target = document.clone();
        target.commit(tx).unwrap();
        let new_parent = plan.new_root_ids[0];
        assert_eq!(target.nodes().get(new_parent).unwrap().children.len(), 1);
        assert_eq!(target.nodes().len(), 4);
    }

    #[test]
    fn copy_paste_preserves_node_tags() {
        let (mut document, parent, _, _) = doc_with_nodes();
        let actor = ActorId::from_u128(1);
        let tag = crate::NodeTag::new("重要", "需要优先处理");
        let tx = TransactionId::new();
        let command = Command::new(
            EventId::new(),
            tx,
            actor,
            Revision::new(3, actor),
            vec![],
            ResolvedCommand::SetNodeTags {
                id: parent,
                tags: vec![tag.clone()],
            },
        );
        document
            .commit(crate::Transaction::new(tx, actor, vec![command]))
            .unwrap();
        let payload = copy_graph(&document, &[parent]).unwrap();
        assert_eq!(payload.nodes[0].tags, vec![tag.clone()]);
        let params = PasteParams {
            target_center: Point2D::from_f64(100.0, 100.0),
            actor,
            transaction: TransactionId::new(),
        };
        let plan = paste_commands(&payload, &document, &params, &mut 0).unwrap();
        let mut target = document.clone();
        target
            .commit(crate::Transaction::new(
                params.transaction,
                params.actor,
                plan.commands,
            ))
            .unwrap();
        assert_eq!(
            target.nodes().get(plan.new_root_ids[0]).unwrap().tags,
            vec![tag]
        );
    }

    #[test]
    fn system_json_round_trip_and_kind_check() {
        let (document, parent, _, _) = doc_with_nodes();
        let payload = copy_graph(&document, &[parent]).unwrap();
        let json = payload.to_system_json().unwrap();
        assert_eq!(ClipboardPayload::parse_system_json(&json).unwrap(), payload);
        assert!(matches!(
            ClipboardPayload::parse_system_json("not json"),
            Err(ClipboardError::Malformed(_))
        ));
    }

    #[test]
    fn delete_commands_only_targets_selection_roots() {
        let (document, parent, _, _) = doc_with_nodes();
        let commands = delete_commands(
            &document,
            &[parent],
            ActorId::from_u128(1),
            TransactionId::new(),
        );
        assert_eq!(commands.len(), 1);
        assert_eq!(
            commands[0].payload,
            ResolvedCommand::RemoveNode { id: parent }
        );
    }
}
