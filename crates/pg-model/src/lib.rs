//! Graph data structures for the native Project Graph-like editor.

mod edge;
mod graph;
mod id;
mod node;

pub use edge::{ConnectionSide, Edge, EdgeKind};
pub use graph::{Graph, GraphError};
pub use id::{EdgeId, NodeId};
pub use node::{DEFAULT_NODE_SIZE, Node, NodeKind};
