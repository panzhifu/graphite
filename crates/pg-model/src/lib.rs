//! Graph data structures for the native Project Graph-like editor.

mod edge;
mod flags;
mod graph;
mod id;
mod node;
mod node_type;
mod payload;
mod port;

pub use edge::{ConnectionSide, Edge, EdgeKind, EdgeStyle};
pub use flags::NodeFlags;
pub use graph::{Graph, GraphError};
pub use id::{EdgeId, NodeId};
pub use node::{DEFAULT_NODE_SIZE, Node};
pub use node_type::NodeTypeId;
pub use payload::{TEXT_PAYLOAD_TEXT_KEY, TextPayload};
pub use port::{
    DEFAULT_INPUT_PORT, DEFAULT_OUTPUT_PORT, Port, PortDataType, PortDirection, PortId,
};
