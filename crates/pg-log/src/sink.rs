//! Log sinks: stderr, rotating JSON-lines file, and in-memory ring buffer.

use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::{LogConfig, LogEntry};
use pg_error::{AppError, AppResult, ErrorCode};

fn io_at(path: &Path, context: &str, source: std::io::Error) -> AppError {
    AppError::new(
        ErrorCode::StorageIoError,
        format!("{context}: {}", path.display()),
    )
    .with_source(source)
    .with_field("path", path.display().to_string())
}

pub trait LogSink: Send + Sync {
    fn write(&self, entry: &LogEntry);
    fn flush(&self) {}
}

#[derive(Debug, Default)]
pub struct StderrSink;

impl LogSink for StderrSink {
    fn write(&self, entry: &LogEntry) {
        let _ = writeln!(
            std::io::stderr().lock(),
            "{} {} {} {}",
            entry.timestamp,
            entry.level,
            entry.target,
            entry.message
        );
    }
}

pub struct RingSink {
    buffer: Arc<Mutex<VecDeque<LogEntry>>>,
    capacity: usize,
}

impl RingSink {
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer: Arc::new(Mutex::new(VecDeque::with_capacity(capacity))),
            capacity,
        }
    }

    pub fn handle(&self) -> Arc<Mutex<VecDeque<LogEntry>>> {
        Arc::clone(&self.buffer)
    }
}

impl LogSink for RingSink {
    fn write(&self, entry: &LogEntry) {
        if self.capacity > 0
            && let Ok(mut buffer) = self.buffer.lock()
        {
            if buffer.len() == self.capacity {
                buffer.pop_front();
            }
            buffer.push_back(entry.clone());
        }
    }
}

pub struct FileSink {
    path: PathBuf,
    max_bytes: u64,
    max_archives: usize,
    current: Mutex<(File, u64)>,
}

impl FileSink {
    pub fn open(config: &LogConfig) -> AppResult<Self> {
        std::fs::create_dir_all(&config.directory)
            .map_err(|error| io_at(&config.directory, "creating log directory", error))?;
        let path = config.directory.join(&config.file_name);
        regular_log(&path)?;
        let (file, size) = Self::open_file(&path)?;
        Ok(Self {
            path,
            max_bytes: config.max_bytes,
            max_archives: config.max_archives,
            current: Mutex::new((file, size)),
        })
    }

    fn open_file(path: &Path) -> AppResult<(File, u64)> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| io_at(path, "opening log file", error))?;
        let size = file
            .metadata()
            .map_err(|error| io_at(path, "reading log file metadata", error))?
            .len();
        Ok((file, size))
    }

    fn rotate(&self) -> AppResult<(File, u64)> {
        // graph.1.log <- graph.log, graph.2.log <- graph.1.log, ...
        for index in (1..=self.max_archives).rev() {
            let from = archived_path(&self.path, index - 1);
            let to = archived_path(&self.path, index);
            if regular_log(&from)? {
                regular_log(&to)?;
                std::fs::rename(&from, &to)
                    .map_err(|error| io_at(&from, "rotating log file", error))?;
            }
        }
        Self::open_file(&self.path)
    }

    pub(crate) fn try_write(&self, entry: &LogEntry) -> AppResult<()> {
        let line = format!("{}\n", entry.to_json_line());
        let mut guard = self
            .current
            .lock()
            .map_err(|_| AppError::operation_failed("log sink lock poisoned"))?;
        let needed = line.len() as u64;
        if self.max_bytes > 0 && guard.1 > 0 && guard.1.saturating_add(needed) > self.max_bytes {
            *guard = self.rotate()?;
        }
        guard
            .0
            .write_all(line.as_bytes())
            .map_err(|e| io_at(&self.path, "writing log file", e))?;
        guard.1 += needed;
        Ok(())
    }

    pub(crate) fn try_flush(&self) -> AppResult<()> {
        self.current
            .lock()
            .map_err(|_| AppError::operation_failed("log sink lock poisoned"))?
            .0
            .flush()
            .map_err(|e| io_at(&self.path, "flushing log file", e))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn regular_log(path: &Path) -> AppResult<bool> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io_at(path, "checking log path", e)),
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(AppError::new(
            ErrorCode::StorageIoError,
            "expected a regular log file",
        )),
    }
}

fn archived_path(path: &Path, index: usize) -> PathBuf {
    if index == 0 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("graphite");
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("log");
    path.with_file_name(format!("{stem}.{index}.{extension}"))
}

impl LogSink for FileSink {
    fn write(&self, entry: &LogEntry) {
        let _ = self.try_write(entry);
    }

    fn flush(&self) {
        let _ = self.try_flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LogEntry;

    fn entry(seq: u64) -> LogEntry {
        LogEntry {
            seq,
            timestamp: "2026-12-12T00:00:00Z".into(),
            level: "INFO".into(),
            target: "pg_test".into(),
            message: format!("message {seq}"),
            fields: Default::default(),
        }
    }

    #[test]
    fn ring_sink_keeps_last_entries() {
        let sink = RingSink::new(2);
        let handle = sink.handle();
        sink.write(&entry(1));
        sink.write(&entry(2));
        sink.write(&entry(3));
        let entries = handle.lock().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].seq, 2);
        assert_eq!(entries[1].seq, 3);
    }

    #[test]
    fn file_sink_writes_json_lines_and_rotates() {
        let root = std::env::temp_dir().join(format!("graphite-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let config = LogConfig {
            directory: root.clone(),
            file_name: "graphite.log".into(),
            max_bytes: 120,
            max_archives: 2,
            ..LogConfig::default()
        };
        let sink = FileSink::open(&config).unwrap();
        for seq in 0..8 {
            sink.write(&entry(seq));
        }
        sink.flush();
        let lines = std::fs::read_to_string(sink.path()).unwrap();
        assert!(
            lines
                .lines()
                .all(|line| LogEntry::from_json_line(line).is_ok())
        );
        assert!(root.join("graphite.1.log").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn archived_path_numbering() {
        let path = Path::new("logs/graphite.log");
        assert_eq!(archived_path(path, 0), path);
        assert_eq!(archived_path(path, 2), PathBuf::from("logs/graphite.2.log"));
    }
}
