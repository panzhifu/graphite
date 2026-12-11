//! Graph data structures for the native Project Graph-like editor.

mod edge;
mod flags;
mod graph;
mod id;
mod legacy;
mod node;
mod node_type;
mod port;

pub use edge::{ConnectionSide, Edge, EdgeKind, EdgeStyle};
pub use flags::NodeFlags;
pub use graph::{Graph, GraphError};
pub use id::{EdgeId, NodeId};
pub use legacy::{
    LegacyEdge, LegacyNode, LegacyNodeKind, legacy_text_node, migrate_legacy_edges,
    migrate_legacy_nodes,
};
pub use node::{DEFAULT_NODE_SIZE, Node};
pub use node_type::NodeTypeId;
pub use port::{
    DEFAULT_INPUT_PORT, DEFAULT_OUTPUT_PORT, Port, PortDataType, PortDirection, PortId,
};
