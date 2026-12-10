//! Bounded file logging for ProGraph applications.

mod logger;

pub use logger::{LogConfig, flush, init, safe_path};
