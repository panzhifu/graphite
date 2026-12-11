//! Graph data structures for the native Project Graph-like editor.

mod edge;
mod flags;
mod graph;
mod id;
mod material;
mod node;
mod payload;
mod port;

pub use edge::{ConnectionSide, Edge, EdgeKind, EdgeStyle};
pub use flags::NodeFlags;
pub use graph::{Graph, GraphError};
pub use id::{
    ActorId, AssetId, CameraId, CanvasId, EdgeId, NodeId, OperationId,
};
pub use material::MaterialType;
pub use node::{DEFAULT_NODE_SIZE, Node};
pub use payload::{TEXT_PAYLOAD_TEXT_KEY, TextPayload};
pub use port::{
    DEFAULT_INPUT_PORT, DEFAULT_OUTPUT_PORT, Port, PortDataType, PortDirection, PortId,
};
