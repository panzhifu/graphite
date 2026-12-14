//! Deterministic data transfer and execution for Graphite node graphs.
//!
//! This crate is pure logic: it reads a [`pg_model::Document`], computes port
//! values, and returns commands. It never mutates the document itself — the
//! host submits the returned commands through `CommandEngine` so every edit
//! keeps the same ABAC, event and undo path.
//!
//! No GPUI types cross this boundary.

pub mod engine;
pub mod error;
pub mod executor;
pub mod transfer;
pub mod value;

pub use engine::{DataflowEngine, ExecutionMode, ExecutionReport, report_transaction};
pub use error::ExecutionError;
pub use executor::{ExecutionContext, ExecutorRegistry, NodeExecutor, PassthroughExecutor};
