//! Global logger implementing the `log` facade, with a queryable handle.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use pg_error::AppError;

use crate::{
    LevelFilter, LogConfig, LogEntry, sink::FileSink, sink::LogSink, sink::RingSink,
    sink::StderrSink,
};

static HANDLE: OnceLock<LoggerHandle> = OnceLock::new();

#[derive(Clone)]
pub struct LoggerHandle {
    ring: Arc<Mutex<VecDeque<LogEntry>>>,
    seq: Arc<AtomicU64>,
    sinks: Arc<Vec<Box<dyn LogSink>>>,
}

impl LoggerHandle {
    pub fn current_seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }

    /// Write a fully structured entry (including fields) through every sink.
    pub fn record_structured(&self, entry: LogEntry) {
        let mut entry = entry;
        entry.seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        for sink in self.sinks.iter() {
            sink.write(&entry);
        }
    }

    pub fn entries_since(
        &self,
        seq: u64,
        level: Option<LevelFilter>,
        target_prefix: Option<&str>,
    ) -> Vec<LogEntry> {
        let guard = match self.ring.lock() {
            Ok(guard) => guard,
            Err(_) => return Vec::new(),
        };
        guard
            .iter()
            .filter(|entry| entry.seq > seq)
            .filter(|entry| {
                level.is_none_or(|level| LevelFilter::parse_level(&entry.level) <= level)
            })
            .filter(|entry| target_prefix.is_none_or(|prefix| entry.target.starts_with(prefix)))
            .cloned()
            .collect()
    }

    pub fn errors(&self) -> Vec<LogEntry> {
        self.entries_since(0, Some(LevelFilter::Error), None)
    }
}

use std::collections::VecDeque;

struct Logger {
    filter: LevelFilter,
    sinks: Arc<Vec<Box<dyn LogSink>>>,
    seq: Arc<AtomicU64>,
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.filter.accepts(metadata.level()) && targets_our_crates(metadata.target())
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = LogEntry {
            seq,
            timestamp: now_timestamp(),
            level: record.level().as_str().to_string(),
            target: record.target().to_string(),
            message: record.args().to_string(),
            fields: BTreeMap::new(),
        };
        for sink in self.sinks.iter() {
            sink.write(&entry);
        }
    }

    fn flush(&self) {
        for sink in self.sinks.iter() {
            sink.flush();
        }
    }
}

fn targets_our_crates(target: &str) -> bool {
    target.starts_with("pg") || target.starts_with("graphite")
}

fn now_timestamp() -> String {
    // No chrono dependency: seconds since UNIX epoch is sufficient for ordering.
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format!("{seconds}")
}

/// Install the global logger. Returns a handle for structured queries.
pub fn init(config: &LogConfig) -> pg_error::AppResult<LoggerHandle> {
    let file_sink = FileSink::open(config)?;
    let ring_sink = RingSink::new(1000);
    let ring = ring_sink.handle();
    let sinks: Arc<Vec<Box<dyn LogSink>>> = Arc::new(vec![
        Box::new(StderrSink),
        Box::new(file_sink),
        Box::new(ring_sink),
    ]);
    let logger = Logger {
        filter: config.level,
        sinks: Arc::clone(&sinks),
        seq: Arc::new(AtomicU64::new(0)),
    };
    let handle = LoggerHandle {
        ring,
        seq: Arc::clone(&logger.seq),
        sinks,
    };
    log::set_boxed_logger(Box::new(logger)).map_err(|error| {
        pg_error::AppError::operation_failed("installing log logger").with_source(error)
    })?;
    log::set_max_level(config.level.to_log_level_filter());
    install_panic_hook();
    let _ = HANDLE.set(handle.clone());
    Ok(handle)
}

impl LevelFilter {
    pub(crate) fn to_log_level_filter(self) -> log::LevelFilter {
        match self {
            Self::Off => log::LevelFilter::Off,
            Self::Error => log::LevelFilter::Error,
            Self::Warn => log::LevelFilter::Warn,
            Self::Info => log::LevelFilter::Info,
            Self::Debug => log::LevelFilter::Debug,
            Self::Trace => log::LevelFilter::Trace,
        }
    }
}

pub fn handle() -> Option<LoggerHandle> {
    HANDLE.get().cloned()
}

pub fn flush() {
    log::logger().flush();
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("unknown");
        log::error!("panic: {payload}");
        flush();
        previous(info);
    }));
}

/// Replace a home-directory prefix with `~` for privacy-friendly paths.
pub fn safe_path(path: &str) -> String {
    let home = std::env::home_dir();
    redact_home(path, home.as_deref().and_then(std::path::Path::to_str))
}

fn redact_home(path: &str, home: Option<&str>) -> String {
    if let Some(prefix) = home.filter(|v| !v.is_empty())
        && let Some(rest) = path.strip_prefix(prefix)
        && (rest.is_empty() || rest.starts_with(std::path::is_separator))
    {
        return format!("~{rest}");
    }
    path.to_owned()
}

/// Log an AppError with its full chain and structured fields.
pub fn log_error(error: &AppError) {
    let chain = error.chain().join(" -> ");
    if let Some(handle) = handle() {
        let mut fields = error.fields.clone();
        fields.insert("code".into(), error.code.as_str().into());
        fields.insert("severity".into(), error.severity.to_string());
        fields.insert("chain".into(), chain.clone());
        handle.record_structured(LogEntry {
            seq: 0,
            timestamp: now_timestamp(),
            level: log::Level::Error.as_str().to_string(),
            target: "pg_error".into(),
            message: format!("[{}] {}", error.code, error.message),
            fields,
        });
    } else {
        log::error!("[{}] {} [{}]", error.code, error.message, chain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_path_hides_home() {
        assert_eq!(redact_home("/home/test/a", Some("/home/test")), "~/a");
        assert_eq!(
            redact_home("/home/test2/a", Some("/home/test")),
            "/home/test2/a"
        );
        if let Some(home) = std::env::home_dir() {
            let path = home.join(".config").join("graphite").join("config.json");
            assert_eq!(
                safe_path(&path.to_string_lossy()),
                std::path::Path::new("~")
                    .join(".config")
                    .join("graphite")
                    .join("config.json")
                    .to_string_lossy()
            );
        }
    }

    #[test]
    fn logger_handle_filters_and_structured_fields() {
        use crate::RingSink;
        let ring_sink = RingSink::new(10);
        let ring = ring_sink.handle();
        let sinks: Arc<Vec<Box<dyn LogSink>>> = Arc::new(vec![Box::new(ring_sink)]);
        let handle = LoggerHandle {
            ring: Arc::clone(&ring),
            seq: Arc::new(AtomicU64::new(0)),
            sinks,
        };

        let mut fields = BTreeMap::new();
        fields.insert("code".to_string(), "UNKNOWN_NODE".to_string());
        handle.record_structured(LogEntry {
            seq: 0,
            timestamp: "0".into(),
            level: "ERROR".into(),
            target: "pg_error".into(),
            message: "node missing".into(),
            fields,
        });
        handle.record_structured(LogEntry {
            seq: 0,
            timestamp: "0".into(),
            level: "INFO".into(),
            target: "pg_model::document".into(),
            message: "info".into(),
            fields: Default::default(),
        });

        assert_eq!(handle.errors().len(), 1);
        assert_eq!(handle.entries_since(0, None, Some("pg_model")).len(), 1);
        let error = &handle.errors()[0];
        assert_eq!(error.seq, 1);
        assert_eq!(
            error.fields.get("code").map(String::as_str),
            Some("UNKNOWN_NODE")
        );
        let json = error.to_json_line();
        assert!(json.contains("UNKNOWN_NODE"));
    }

    #[test]
    fn targets_our_crates_filtering() {
        assert!(targets_our_crates("pg_model::document"));
        assert!(targets_our_crates("graphite"));
        assert!(!targets_our_crates("rand::rngs"));
    }
}
