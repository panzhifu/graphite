//! Deterministic canvas document core for Graphite.
//!
//! The document state is the source of truth. Commands flow through a single
//! pipeline; the event log only powers undo, collaboration and sync.

pub mod abac;
pub mod attribute;
mod business_history;
pub use business_history::{
    BusinessChange, BusinessHandler, BusinessReceipt, BusinessRejection, HistoryDirection,
    HistoryError, PendingRecovery,
};
pub mod clipboard;
pub mod collision;
pub mod command;
pub mod component;
pub mod composite;
pub mod conflict;
pub mod crdt;
pub mod data;
pub mod doc_state;
pub mod document;
pub mod document_access;
pub mod document_apply;
mod document_history;
mod document_rules;
pub mod engine;
pub mod errors;
pub mod event;
pub mod frontier;
pub mod geometry;
pub mod group;
pub mod id;
pub mod migration;
pub mod node;
pub mod node_type;
pub mod operation;
pub mod oplog;
pub mod payload;
pub mod plugin;
pub mod ports;
pub mod principal;
pub use ports::{
    Connection, DEFAULT_EDGE_KIND, Endpoint, PORTS, Port, PortDirection, PortPair, PortSide,
    has_declared_ports,
};
pub mod project;
pub mod render_tree;
pub mod rtree;
pub mod snapshot;
pub mod spatial;
pub mod style;
pub mod sync;
pub mod text;
pub mod undo_manager;
pub mod version_vector;

pub use abac::{Decision, Policy, PolicySet};
pub use attribute::{AttrValue, Attributes};
pub use clipboard::{
    CLIPBOARD_KIND, CLIPBOARD_VERSION, ClipboardEdge, ClipboardError, ClipboardNode,
    ClipboardPayload, PasteParams, PastePlan, copy_graph, delete_commands, paste_commands,
};
pub use command::{AttributeTarget, Command, ReadSet, ResolvedCommand};
pub use component::{
    AssetRef, AssetStore, ComponentId, ComponentSchema, ComponentStore, FieldDef, FieldType,
};
pub use composite::{
    BLOCKS_KEY, BLOCKS_VERSION, BlockId, BlockKind, COMPOSITE_KIND, CompositeBlocks,
    CompositeError, ContentBlock, blocks_of, is_composite,
};
pub use conflict::{CommitResult, Conflict};
pub use data::{DataValue, PortValues};
pub use doc_state::DocState;
pub use document::Document;
pub use document_rules::{DocumentRules, NodeVisibility};
pub use engine::{CommandEngine, CommittedEdit, EngineError};
pub use event::{Event, EventLog, InverseOp, Transaction};
pub use frontier::{Frontiers, OpId};
pub use geometry::{WorldBounds, compute_world_bounds, descendants, is_ancestor, would_cycle};
pub use group::{
    AUTO_FIT_KEY, DEFAULT_PADDING, GROUP_KIND, GroupError, GroupPlan, PADDING_KEY, TITLE_KEY,
    auto_fit_ancestor, auto_fit_of, fit_command, group_members, is_collapsed, is_group,
    is_group_id, padding_of, plan_group, plan_ungroup, set_auto_fit, set_padding, visual_rect,
    world_rect,
};
pub use id::{
    ActorId, AssetId, CanvasId, DocumentId, EdgeId, EventId, KindId, NodeId, OperationId,
    ProjectId, Revision, TransactionId,
};
pub use migration::{Migration, MigrationFn, MigrationRegistry};
pub use node::{Arena, Edge, EdgeFlags, Node, NodeFlags, SizeAdjust};
pub use node_type::{
    NOTE_KIND, NodeOperationDescriptor, NodeOperationRegistry, NodeTypeDescriptor, SIMPLE_NOTE_KIND,
};
pub use operation::{
    MOVE_NODE, MoveNodeError, MoveNodeOutcome, MoveNodePlan, MoveNodeRequest, plan_move_node,
};
pub use oplog::{OpEntry, OpLog};
pub use payload::{NodePayload, from_attr_json, to_attr_json};
pub use plugin::{
    AgentToolDescriptor, Color, NodeView, Plugin, PluginRegistry, RenderDescriptor, Stroke,
    ToolDescriptor, ValidationError,
};
pub use principal::{Action, Principal, PrincipalKind};
pub use project::{PROJECT_FORMAT_VERSION, ProjectManifest};
pub use render_tree::{
    RenderNode, RenderTree, build_render_tree, build_render_tree_for_camera,
    build_render_tree_for_viewport,
};
pub use rtree::{REntry, RNode, RTree};
pub use snapshot::{BINARY_VERSION, DocumentSnapshot, MAGIC};
pub use spatial::SpatialIndex;
pub use style::{
    NodeStyle, STYLE_KEY, default_style_for_kind, resolve_style, resolve_style_from_attributes,
};
pub use sync::{ChangeSet, SyncCursor};
pub use text::{CharId, TextBuffer, TextOp};
pub use undo_manager::{UndoEntry, UndoManager};
pub use version_vector::VersionVector;

pub use pg_geometry::{
    Camera, DEFAULT_SCALE, Fixed, MAX_SCALE, MIN_SCALE, Point2D, Rect, Size2D, Transform2D,
    Vector2D,
};
