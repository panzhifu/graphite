//! Global logger implementing the `log` facade, with a queryable handle.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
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
    seq: Arc<AtomicU64>,
    filter: LevelFilter,
    memory: Arc<RingSink>,
    file: Option<Arc<FileSink>>,
    failed: Arc<AtomicBool>,
    global: Arc<AtomicBool>,
}

impl LoggerHandle {
    fn new(config: &LogConfig) -> Self {
        let memory = Arc::new(RingSink::new(1000));
        let file = if config.level == LevelFilter::Off {
            None
        } else {
            FileSink::open(config).ok().map(Arc::new)
        };
        let handle = Self {
            memory,
            seq: Arc::new(AtomicU64::new(0)),
            filter: config.level,
            file,
            failed: Arc::new(AtomicBool::new(false)),
            global: Arc::new(AtomicBool::new(false)),
        };
        if handle.file.is_none() && handle.filter != LevelFilter::Off {
            handle.disable_file();
        }
        handle
    }

    /// True when file output failed or another logger owns the global facade.
    pub fn is_degraded(&self) -> bool {
        self.failed.load(Ordering::Relaxed) || !self.global.load(Ordering::Relaxed)
    }

    fn disable_file(&self) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            self.notice("file logging unavailable");
        }
    }

    fn notice(&self, message: &'static str) {
        if self.filter.accepts(log::Level::Warn) {
            self.local(&LogEntry {
                seq: self.next_seq(),
                timestamp: now_timestamp(),
                level: "WARN".into(),
                target: "pg_log".into(),
                message: message.into(),
                fields: BTreeMap::new(),
            });
        }
    }

    fn local(&self, entry: &LogEntry) {
        self.memory.write(entry);
        StderrSink.write(entry);
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn current_seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }

    pub fn record_structured(&self, entry: LogEntry) {
        let Ok(level) = entry.level.parse::<log::Level>() else {
            return;
        };
        self.record(level, &entry.target, entry.fields);
    }

    fn record(&self, level: log::Level, target: &str, mut fields: BTreeMap<String, String>) {
        if !self.filter.accepts(level) || !targets_our_crates(target) {
            return;
        }
        fields.retain(|key, value| pg_error::is_diagnostic_field(key, value));
        let target = safe_target(target);
        let message = match fields.get("code") {
            Some(code) => format!("operation failed [{code}]"),
            None if target == "pg_log::panic" => "application panic".into(),
            None => format!("{target} {}", level.as_str()),
        };
        let entry = LogEntry {
            seq: self.next_seq(),
            timestamp: now_timestamp(),
            level: level.as_str().into(),
            target: target.into(),
            message,
            fields,
        };
        self.local(&entry);
        if !self.failed.load(Ordering::Relaxed)
            && let Some(file) = &self.file
            && file.try_write(&entry).is_err()
        {
            self.disable_file();
        }
    }

    pub fn entries_since(
        &self,
        seq: u64,
        level: Option<LevelFilter>,
        target_prefix: Option<&str>,
    ) -> Vec<LogEntry> {
        let ring = self.memory.handle();
        let guard = match ring.lock() {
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

impl log::Log for LoggerHandle {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.filter.accepts(metadata.level()) && targets_our_crates(metadata.target())
    }

    fn log(&self, record: &log::Record<'_>) {
        self.record(record.level(), record.target(), BTreeMap::new());
    }

    fn flush(&self) {
        if !self.failed.load(Ordering::Relaxed)
            && let Some(file) = &self.file
            && file.try_flush().is_err()
        {
            self.disable_file();
        }
    }
}

fn safe_target(target: &str) -> &str {
    match target {
        "pg_log::panic"
        | "pg_model::document"
        | "pg_agent_core::plugin_tools"
        | "pg_interaction::action"
        | "pg_storage::store" => target,
        _ => match target.split("::").next() {
            Some(
                name @ ("graphite" | "pg_app" | "pg_error" | "pg_agent_core" | "pg_model"
                | "pg_storage" | "pg_history" | "pg_interaction" | "pg_shortcuts"
                | "pg_wasm" | "pg_log" | "pg_config" | "pg_workflow" | "pg_plugin_host"),
            ) => name,
            _ => "graphite",
        },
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

/// The first initialization sets the process filter. When installation or file
/// output fails, the returned handle still accepts safe structured entries.
pub fn init(config: &LogConfig) -> pg_error::AppResult<LoggerHandle> {
    let handle = HANDLE.get_or_init(|| {
        let handle = LoggerHandle::new(config);
        if log::set_boxed_logger(Box::new(handle.clone())).is_ok() {
            handle.global.store(true, Ordering::Relaxed);
            log::set_max_level(config.level.to_log_level_filter());
            install_panic_hook();
        } else {
            handle.notice("global logger unavailable");
        }
        handle
    });
    Ok(handle.clone())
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
    if let Some(handle) = HANDLE.get() {
        log::Log::flush(handle);
    } else {
        log::logger().flush();
    }
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|_| {
        log::error!(target: "pg_log::panic", "application panic");
        flush();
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

pub fn log_error(error: &AppError) {
    if let Some(handle) = HANDLE.get() {
        if handle.filter.accepts(log::Level::Error) {
            handle.record(log::Level::Error, "pg_error", error.diagnostic_fields());
        }
    } else {
        log::error!(target: "pg_error", "operation failed [{}]", error.code);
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
        let handle = LoggerHandle::new(&LogConfig {
            level: LevelFilter::Off,
            ..Default::default()
        });
        let handle = LoggerHandle {
            filter: LevelFilter::Info,
            ..handle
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
        assert!(!json.contains("node missing"));
    }

    #[test]
    fn targets_our_crates_filtering() {
        assert!(targets_our_crates("pg_model::document"));
        assert!(targets_our_crates("graphite"));
        assert!(!targets_our_crates("rand::rngs"));
    }
}
