//! Lightweight structured logging built on the `log` facade.

pub mod logger;
pub mod sink;

pub use logger::{LoggerHandle, flush, handle, init, log_error, safe_path};
pub use sink::{FileSink, RingSink, StderrSink};

use pg_error::{AppError, AppResult, ErrorCode};
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

/// Log configuration (mirrors `pg_config::LogConfig` without a dependency).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogConfig {
    pub directory: PathBuf,
    pub file_name: String,
    pub max_bytes: u64,
    pub max_archives: usize,
    pub level: LevelFilter,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            directory: PathBuf::from("logs"),
            file_name: "graphite.log".into(),
            max_bytes: 1024 * 1024,
            max_archives: 3,
            level: LevelFilter::Info,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LevelFilter {
    Off,
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl LevelFilter {
    pub fn parse_level(value: &str) -> Self {
        match value.to_ascii_lowercase().as_str() {
            "off" => Self::Off,
            "error" => Self::Error,
            "warn" => Self::Warn,
            "debug" => Self::Debug,
            "trace" => Self::Trace,
            _ => Self::Info,
        }
    }

    pub fn accepts(self, level: log::Level) -> bool {
        let incoming = match level {
            log::Level::Error => Self::Error,
            log::Level::Warn => Self::Warn,
            log::Level::Info => Self::Info,
            log::Level::Debug => Self::Debug,
            log::Level::Trace => Self::Trace,
        };
        incoming <= self && self != Self::Off
    }
}

impl fmt::Display for LevelFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Off => "OFF",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        };
        f.write_str(name)
    }
}

/// One structured log record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub seq: u64,
    pub timestamp: String,
    pub level: String,
    pub target: String,
    pub message: String,
    pub fields: BTreeMap<String, String>,
}

impl LogEntry {
    pub fn to_json_line(&self) -> String {
        let fields: serde_json::Map<String, serde_json::Value> = self
            .fields
            .iter()
            .map(|(key, value)| (key.clone(), serde_json::Value::String(value.clone())))
            .collect();
        let value = serde_json::json!({
            "seq": self.seq,
            "timestamp": self.timestamp,
            "level": self.level,
            "target": self.target,
            "message": self.message,
            "fields": fields,
        });
        value.to_string()
    }

    pub fn from_json_line(line: &str) -> AppResult<Self> {
        let value: serde_json::Value = serde_json::from_str(line).map_err(|error| {
            AppError::new(ErrorCode::InvalidArgument, "invalid log line").with_source(error)
        })?;
        let fields = value
            .get("fields")
            .and_then(serde_json::Value::as_object)
            .map(|object| {
                object
                    .iter()
                    .map(|(key, entry)| (key.clone(), entry.as_str().unwrap_or("").to_string()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            seq: value
                .get("seq")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            timestamp: value
                .get("timestamp")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string(),
            level: value
                .get("level")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string(),
            target: value
                .get("target")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string(),
            message: value
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string(),
            fields,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_filter_ordering() {
        assert!(LevelFilter::Info.accepts(log::Level::Error));
        assert!(LevelFilter::Info.accepts(log::Level::Info));
        assert!(!LevelFilter::Info.accepts(log::Level::Debug));
        assert!(!LevelFilter::Off.accepts(log::Level::Error));
        assert_eq!(LevelFilter::parse_level("debug"), LevelFilter::Debug);
        assert_eq!(LevelFilter::parse_level("nonsense"), LevelFilter::Info);
    }

    #[test]
    fn log_entry_json_round_trip() {
        let mut fields = BTreeMap::new();
        fields.insert("node".to_string(), "0000..1".to_string());
        let entry = LogEntry {
            seq: 7,
            timestamp: "2026-12-12T00:00:00Z".into(),
            level: "ERROR".into(),
            target: "pg_model::document".into(),
            message: "permission denied".into(),
            fields,
        };
        let line = entry.to_json_line();
        assert_eq!(LogEntry::from_json_line(&line).unwrap(), entry);
    }
}
