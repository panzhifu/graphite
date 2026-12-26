use serde::{Deserialize, Serialize};

use crate::{
    ActorId, AttrValue, Attributes, ComponentId, EdgeId, EventId, KindId, NodeId, Revision,
    TransactionId, Transform2D,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ReadSet {
    Node { id: NodeId, version: u64 },
    Edge(EdgeId),
    Children(NodeId),
    Any,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ResolvedCommand {
    AddNode {
        id: NodeId,
        kind: KindId,
        parent: Option<NodeId>,
        position: u8,
        transform: Transform2D,
    },
    RemoveNode {
        id: NodeId,
    },
    SetTransform {
        id: NodeId,
        transform: Transform2D,
    },
    SetNodeFlag {
        id: NodeId,
        flag: u32,
        enabled: bool,
    },
    SetAttribute {
        target: AttributeTarget,
        key: String,
        value: AttrValue,
    },
    SetParent {
        id: NodeId,
        parent: Option<NodeId>,
        position: u8,
    },
    AddEdge {
        id: EdgeId,
        kind: KindId,
        source: NodeId,
        target: NodeId,
    },
    RemoveEdge {
        id: EdgeId,
    },
    SetComponent {
        node: NodeId,
        component: ComponentId,
        values: Attributes,
    },
    /// Apply already-resolved CRDT text operations to a node's text buffer.
    EditText {
        node: NodeId,
        ops: Vec<crate::TextOp>,
    },
    RenameNode {
        id: NodeId,
        name: String,
    },
    /// Enable or clear several semantic flag bits at once.
    SetNodeFlags {
        id: NodeId,
        flags: u32,
        enabled: bool,
    },
    RemoveAttribute {
        target: AttributeTarget,
        key: String,
    },
    RemoveComponent {
        node: NodeId,
        component: ComponentId,
    },
    ReorderChild {
        parent: Option<NodeId>,
        id: NodeId,
        position: u8,
    },
    /// Plugin-defined operation. Undo requires the payload to contain enough
    /// information to re-apply an inverse (developer convention).
    Custom {
        target: Option<NodeId>,
        kind: KindId,
        operation: String,
        payload: serde_json::Value,
    },
    ConnectPorts {
        id: EdgeId,
        kind: KindId,
        connection: crate::Connection,
    },
    ReconnectPorts {
        id: EdgeId,
        connection: crate::Connection,
    },
    ResizeNode {
        id: NodeId,
        transform: Transform2D,
        mode: crate::SizeAdjust,
    },
    /// Compensating operation carrying the exact inverses to roll back.
    /// Both local and remote replicas apply the same inverses via `apply`.
    UndoTransaction {
        transaction: TransactionId,
        inverse_ops: Vec<crate::InverseOp>,
    },
    /// Compensating operation carrying the original commands to re-apply.
    RedoTransaction {
        transaction: TransactionId,
        payloads: Vec<ResolvedCommand>,
    },
    /// Compare against the node version at transaction start (zero for a new node).
    SetNodeContent {
        id: NodeId,
        content: crate::NodeContent,
        expected_version: u64,
    },
    /// Replace the node's generic tag list.
    SetNodeTags {
        id: NodeId,
        tags: Vec<crate::NodeTag>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttributeTarget {
    Node(NodeId),
    Edge(EdgeId),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub id: EventId,
    pub transaction: TransactionId,
    pub actor: ActorId,
    pub revision: Revision,
    pub reads: Vec<ReadSet>,
    pub payload: ResolvedCommand,
}

impl Command {
    pub fn new(
        id: EventId,
        transaction: TransactionId,
        actor: ActorId,
        revision: Revision,
        reads: Vec<ReadSet>,
        payload: ResolvedCommand,
    ) -> Self {
        Self {
            id,
            transaction,
            actor,
            revision,
            reads,
            payload,
        }
    }
}

impl Command {
    pub fn read_version(&self) -> Option<u64> {
        self.reads.iter().find_map(|read| match read {
            ReadSet::Node { version, .. } => Some(*version),
            _ => None,
        })
    }
}
