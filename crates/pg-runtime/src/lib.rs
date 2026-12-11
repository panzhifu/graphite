//! Stable canvas runtime for Graphite.
//!
//! `pg-runtime` owns documents and exposes command, query, history, viewport,
//! and event APIs. GPUI types never cross this boundary.

mod api;
mod command;
mod document;
mod event;

pub use api::{CanvasApi, DocumentId};
pub use command::{CanvasCommand, CommandBus, CommandError, CommandResult};
pub use document::Document;
pub use event::{CanvasEvent, EdgeView, EventBus, EventHandler, GraphSnapshot, NodeView};
