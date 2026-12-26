use serde::{Deserialize, Serialize};

use crate::{
    ActorId, AttrValue, AttributeTarget, Attributes, Command, ComponentId, Edge, EdgeId, EventId,
    Node, NodeFlags, NodeId, ResolvedCommand, Revision, TransactionId, Transform2D,
};

/// Internal inverse of an applied command. Stored in the event log so undo is
/// exact and does not depend on plugin code or re-parsing intent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InverseOp {
    None,
    RemoveNode(NodeId),
    RestoreNode {
        id: NodeId,
        node: Box<Node>,
        index_in_parent: usize,
        descendants: Vec<(NodeId, Node)>,
        edges: Vec<(EdgeId, Edge)>,
        components: Vec<(NodeId, crate::ComponentId, Attributes)>,
        text_buffers: Vec<(NodeId, crate::TextBuffer)>,
    },
    SetTransform {
        id: NodeId,
        old: Transform2D,
    },
    SetFlags {
        id: NodeId,
        old: NodeFlags,
    },
    SetAttribute {
        target: AttributeTarget,
        key: String,
        old: Option<AttrValue>,
    },
    SetParent {
        id: NodeId,
        old_parent: Option<NodeId>,
        old_position: usize,
    },
    RemoveEdge(EdgeId),
    RestoreEdge {
        id: EdgeId,
        edge: Edge,
    },
    SetComponent {
        node: NodeId,
        component: ComponentId,
        old: Option<Attributes>,
    },
    /// Restore a node's entire text buffer from before the edit.
    SetTextBuffer {
        node: NodeId,
        old: Option<crate::TextBuffer>,
    },
    /// Custom operation: carry an explicit inverse payload supplied by caller.
    Custom {
        target: Option<NodeId>,
        operation: String,
        inverse: Option<serde_json::Value>,
    },
    RestoreSize {
        id: NodeId,
        transform: Transform2D,
        mode: crate::SizeAdjust,
    },
    SetNodeContent {
        id: NodeId,
        old: crate::NodeContent,
    },
    SetNodeTags {
        id: NodeId,
        old: Vec<crate::NodeTag>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: EventId,
    pub transaction: TransactionId,
    pub sequence: u32,
    pub revision: Revision,
    pub actor: ActorId,
    pub payload: ResolvedCommand,
    pub inverse: InverseOp,
    pub timestamp: u64,
}

impl Event {
    pub fn from_command(
        command: Command,
        sequence: u32,
        timestamp: u64,
        inverse: InverseOp,
    ) -> Self {
        Self {
            id: command.id,
            transaction: command.transaction,
            sequence,
            revision: command.revision,
            actor: command.actor,
            payload: command.payload,
            inverse,
            timestamp,
        }
    }

    /// A compensating undo event carrying the exact inverses to replay.
    pub fn new_undo_marker(
        op_id: crate::OpId,
        target: TransactionId,
        timestamp: u64,
        payload: ResolvedCommand,
    ) -> Self {
        Self {
            id: EventId::new(),
            transaction: target,
            sequence: 0,
            revision: op_id.to_revision(),
            actor: op_id.actor,
            payload,
            inverse: InverseOp::None,
            timestamp,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transaction {
    pub id: TransactionId,
    pub actor: ActorId,
    pub commands: Vec<Command>,
}

impl Transaction {
    pub fn new(id: TransactionId, actor: ActorId, commands: Vec<Command>) -> Self {
        Self {
            id,
            actor,
            commands,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventLog {
    entries: Vec<Event>,
}

impl EventLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries(entries: Vec<Event>) -> Self {
        Self { entries }
    }

    pub fn append(&mut self, event: Event) {
        self.entries.push(event);
    }

    pub fn entries(&self) -> &[Event] {
        &self.entries
    }

    pub fn truncate(&mut self, len: usize) {
        self.entries.truncate(len);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
