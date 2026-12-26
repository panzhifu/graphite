//! Unified tool registry and dispatch foundation.
//!
//! The runtime is generic over the host execution context `C` and access
//! identity `A`, so canvas, company, workflow and developer tools can share
//! one registry without coupling the runtime to canvas types.

mod around;
mod dispatcher;
mod operation;
mod policy;
mod registry;
mod schema;
mod tool;

pub use around::{ToolAround, ToolTiming};
pub use dispatcher::StepDispatcher;
pub use operation::{OperationJournal, Pending, Reservation};
pub use policy::{ResolvedToolSet, ToolRestriction};
pub use registry::{AllowAllApproval, CallPolicy, ToolApproval, ToolRegistry};
pub use tool::{RegisterError, Registration, Tool, ToolCall};
