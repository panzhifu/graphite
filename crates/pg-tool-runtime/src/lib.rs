//! Unified tool registry and dispatch foundation.
//!
//! The runtime is generic over the host execution context `C` and access
//! identity `A`, so canvas, company, workflow and developer tools can share
//! one registry without coupling the runtime to canvas types.

mod around;
mod dispatcher;
mod file_lock;
mod operation;
mod policy;
mod registry;
mod schema;
mod tool;

pub use around::{ToolAround, ToolTiming};
pub use dispatcher::StepDispatcher;
pub use file_lock::{FileLockGuard, FileLockManager, file_locks};
pub use operation::{OperationJournal, Pending, Reservation};
pub use policy::{ResolvedToolSet, ToolRestriction};
pub use registry::{AllowAllApproval, CallPolicy, ToolApproval, ToolRegistry};
pub use schema::validate_json;
pub use tool::{
    ListToolsContext, NoArgs, NullableField, RegisterError, Registration, Tool, ToolAdapter,
    ToolCall, ToolDispatch, ToolStreamItem, schema_for_type, serialize_args, terminal_only,
    with_progress,
};
