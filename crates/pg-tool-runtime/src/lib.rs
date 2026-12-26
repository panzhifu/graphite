//! Unified tool registry and dispatch foundation.
//!
//! The runtime is generic over the host execution context `C` and access
//! identity `A`, so canvas, company, workflow and developer tools can share
//! one registry without coupling the runtime to canvas types.

mod dispatcher;
mod policy;
mod registry;
mod tool;

pub use dispatcher::StepDispatcher;
pub use policy::{ResolvedToolSet, ToolRestriction};
pub use registry::{AllowAllApproval, CallPolicy, ToolApproval, ToolRegistry};
pub use tool::{RegisterError, Registration, Tool, ToolCall};
