//! Bounded file logging for Graphite applications.

mod logger;

pub use logger::{LogConfig, flush, init, safe_path};
