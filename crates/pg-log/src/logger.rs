use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use log::{LevelFilter, Log, Metadata, Record};
use pg_error::{AppError, AppResult};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

const IO_RETRY_BACKOFF: Duration = Duration::from_secs(60);
const DEFAULT_MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct LogConfig {
    pub directory: PathBuf,
    pub file_name: String,
    pub max_bytes: u64,
    pub max_archives: u32,
    pub level: LevelFilter,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            directory: PathBuf::from("logs"),
            file_name: "prograph.log".to_string(),
            max_bytes: DEFAULT_MAX_BYTES,
            max_archives: 3,
            level: LevelFilter::Info,
        }
    }
}

impl LogConfig {
    pub fn path(&self) -> PathBuf {
        self.directory.join(&self.file_name)
    }
}

#[derive(Debug)]
struct LogState {
    file: Option<File>,
    rotate_retry_at: Option<Instant>,
    reopen_retry_at: Option<Instant>,
}

struct Logger {
    state: Mutex<LogState>,
    config: LogConfig,
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let target = metadata.target();
        (target.starts_with("pg") || target.starts_with("prograph"))
            && metadata.level() <= self.config.level
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }

        let now = Instant::now();
        let mut state = lock_state(&self.state);

        if state.file.is_none() {
            if state.reopen_retry_at.is_some_and(|at| now < at) {
                return;
            }
            let path = self.config.path();
            let opened = path
                .parent()
                .map(fs::create_dir_all)
                .transpose()
                .and_then(|_| OpenOptions::new().create(true).append(true).open(path));
            match opened {
                Ok(file) => {
                    state.file = Some(file);
                    state.reopen_retry_at = None;
                }
                Err(_) => {
                    state.reopen_retry_at = Some(now + IO_RETRY_BACKOFF);
                    return;
                }
            }
        }

        let oversized = state.file.as_ref().is_some_and(|file| {
            file.metadata()
                .is_ok_and(|meta| meta.len() >= self.config.max_bytes)
        });
        if oversized && state.rotate_retry_at.is_none_or(|at| now >= at) {
            let path = self.config.path();
            match rotate(&mut state.file, &path, self.config.max_archives.max(1)) {
                Ok(()) => state.rotate_retry_at = None,
                Err(_) => state.rotate_retry_at = Some(now + IO_RETRY_BACKOFF),
            }
        }

        let timestamp = timestamp();
        let Some(file) = state.file.as_mut() else {
            return;
        };
        let written = writeln!(
            file,
            "{timestamp} {} {} {}",
            record.level(),
            record.target(),
            record.args()
        )
        .and_then(|_| file.flush());

        if written.is_err() {
            state.file = None;
            state.reopen_retry_at = Some(now + IO_RETRY_BACKOFF);
        }
    }

    fn flush(&self) {
        if let Some(file) = lock_state(&self.state).file.as_mut() {
            let _ = file.flush();
        }
    }
}

fn lock_state(state: &Mutex<LogState>) -> std::sync::MutexGuard<'_, LogState> {
    state.lock().unwrap_or_else(|error| error.into_inner())
}

fn timestamp() -> String {
    let now = OffsetDateTime::now_utc();
    let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    let now = now.to_offset(offset);
    let seconds = offset.whole_seconds();

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}{}{:02}:{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond(),
        if seconds < 0 { '-' } else { '+' },
        seconds.unsigned_abs() / 3600,
        seconds.unsigned_abs() / 60 % 60,
    )
}

fn archive_path(path: &Path, index: u32) -> PathBuf {
    path.with_extension(format!("{index}.log"))
}

fn rotate(file: &mut Option<File>, path: &Path, max_archives: u32) -> std::io::Result<()> {
    if let Some(handle) = file.take() {
        let mut handle = handle;
        let _ = handle.flush();
    }

    let last = archive_path(path, max_archives);
    if last.exists() {
        std::fs::remove_file(&last)?;
    }
    for index in (1..max_archives).rev() {
        let source = archive_path(path, index);
        if source.is_file() {
            let destination = archive_path(path, index + 1);
            let _ = std::fs::remove_file(&destination);
            std::fs::rename(source, destination)?;
        }
    }

    std::fs::rename(path, archive_path(path, 1))?;
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(opened) => {
            *file = Some(opened);
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn open_current_log(path: &Path, max_archives: u32) -> (Option<File>, Option<std::io::Error>) {
    let opened = OpenOptions::new().create(true).append(true).open(path);
    let mut file = match opened {
        Ok(file) => Some(file),
        Err(_) => return (None, None),
    };

    let mut prefix = [0_u8; 64];
    let read = File::open(path).and_then(|mut reader| reader.read(&mut prefix));
    let archive_error = match read {
        Ok(len) if len > 0 => {
            let end = prefix[..len]
                .iter()
                .position(u8::is_ascii_whitespace)
                .unwrap_or(len);
            let current = std::str::from_utf8(&prefix[..end])
                .ok()
                .is_some_and(|value| OffsetDateTime::parse(value, &Rfc3339).is_ok());
            if current {
                None
            } else {
                rotate(&mut file, path, max_archives.max(1)).err()
            }
        }
        Ok(_) => None,
        Err(_) => None,
    };

    (file, archive_error)
}

pub fn init(config: LogConfig) -> AppResult<()> {
    let path = config.path();
    let _ = fs::create_dir_all(&config.directory);
    let (file, archive_error) = open_current_log(&path, config.max_archives.max(1));

    log::set_boxed_logger(Box::new(Logger {
        state: Mutex::new(LogState {
            file,
            rotate_retry_at: None,
            reopen_retry_at: None,
        }),
        config: config.clone(),
    }))
    .map_err(|error| AppError::other(format!("failed to install logger: {error}")))?;
    log::set_max_level(config.level);

    if let Some(error) = archive_error {
        log::warn!(
            "failed to archive an unrecognized log; path={} error={error}",
            safe_path(&path)
        );
    }
    log::info!(target: "pg_app", "logger initialized; path={}", safe_path(&path));
    install_panic_hook();
    Ok(())
}

pub fn flush() {
    log::logger().flush();
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|panic| {
        if let Some(location) = panic.location() {
            log::error!(
                target: "pg_panic",
                "panic at {}:{}",
                safe_path(Path::new(location.file())),
                location.line()
            );
        } else {
            log::error!(target: "pg_panic", "panic at unknown location");
        }
        flush();
    }));
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

pub fn safe_path(path: &Path) -> String {
    let displayed = home_dir()
        .and_then(|home| {
            path.strip_prefix(home)
                .ok()
                .map(|rest| PathBuf::from("~").join(rest))
        })
        .unwrap_or_else(|| path.to_path_buf());
    displayed.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("pg-log-{nanos}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn rotates_current_log_into_archives() {
        let dir = scratch();
        let path = dir.join("test.log");
        let mut file = Some(File::create(&path).unwrap());
        writeln!(file.as_mut().unwrap(), "old").unwrap();

        rotate(&mut file, &path, 3).unwrap();

        assert!(path.exists());
        assert_eq!(fs::read_to_string(archive_path(&path, 1)).unwrap(), "old\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn safe_path_redacts_home_prefix() {
        let home = home_dir().expect("home directory for test");
        let path = home.join("project").join("file.txt");
        assert!(safe_path(&path).starts_with("~/"));
    }
}
