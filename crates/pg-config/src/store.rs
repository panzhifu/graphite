use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use pg_error::{AppError, AppResult};
use serde_json::Value;

use crate::AppConfig;

const READ_PATIENCE: Duration = Duration::from_secs(3);
const READ_RETRY: Duration = Duration::from_millis(100);

type Change = Box<dyn Fn(&mut AppConfig) + Send>;

#[derive(Debug, Clone, Copy)]
pub struct Unsaved(u64);

struct Current {
    settings: AppConfig,
    revision: u64,
    since_copy: Vec<Change>,
}

#[derive(Debug)]
struct Unread {
    failure: String,
    logged: bool,
}

/// Thread-safe configuration store with revision-based background saving.
pub struct ConfigStore {
    path: PathBuf,
    current: Mutex<Current>,
    saving: Mutex<u64>,
    unread: Option<Unread>,
}

impl ConfigStore {
    pub fn load(path: PathBuf) -> Self {
        Self::load_waiting(path, READ_PATIENCE)
    }

    pub fn load_waiting(path: PathBuf, patience: Duration) -> Self {
        migrate_legacy(&path);

        let started = Instant::now();
        let saved = read_with_retry(&path, patience, || started.elapsed());
        let (settings, unread) = match saved {
            Ok(Some(settings)) => (settings, None),
            Ok(None) => (AppConfig::default(), None),
            Err(error) => (
                AppConfig::default(),
                Some(Unread {
                    failure: format!(
                        "{}; path={}; waited_ms={}",
                        error,
                        path.display(),
                        started.elapsed().as_millis()
                    ),
                    logged: false,
                }),
            ),
        };

        let mut settings = settings;
        settings.migrate();
        Self {
            path,
            current: Mutex::new(Current {
                settings,
                revision: 0,
                since_copy: Vec::new(),
            }),
            saving: Mutex::new(0),
            unread,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self) -> AppConfig {
        lock_current(&self.current).settings.clone()
    }

    pub fn unread(&self) -> bool {
        self.unread.is_some()
    }

    pub fn start_failure(&self) -> Option<String> {
        self.unread.as_ref().map(|unread| unread.failure.clone())
    }

    pub fn change(&self, change: impl Fn(&mut AppConfig) + Send + 'static) -> Unsaved {
        let mut current = lock_current(&self.current);
        change(&mut current.settings);
        if !self.unread() {
            current.since_copy.push(Box::new(change));
        }
        current.revision += 1;
        Unsaved(current.revision)
    }

    pub fn save(&self, change: &Unsaved) -> AppResult<()> {
        self.writable()?;
        let mut written = lock_saving(&self.saving);
        if *written >= change.0 {
            return Ok(());
        }

        let (settings, revision) = self.copy();
        write_settings(&self.path, &settings)?;
        *written = revision;
        Ok(())
    }

    pub fn update(&self, change: impl FnOnce(&mut AppConfig)) -> AppResult<AppConfig> {
        self.writable()?;
        let mut written = lock_saving(&self.saving);
        let (mut settings, revision) = self.copy();
        change(&mut settings);
        settings.validate()?;
        write_settings(&self.path, &settings)?;
        *written = revision;

        let mut current = lock_current(&self.current);
        for queued in current.since_copy.drain(..) {
            queued(&mut settings);
        }
        current.settings = settings.clone();
        Ok(settings)
    }

    pub fn flush(&self) -> AppResult<()> {
        let revision = lock_current(&self.current).revision;
        self.save(&Unsaved(revision))
    }

    fn writable(&self) -> AppResult<()> {
        let Some(unread) = &self.unread else {
            return Ok(());
        };
        if !unread.logged {
            log::warn!("settings: not saved, the file could not be read at start");
        }
        Err(AppError::config(unread.failure.clone()))
    }

    fn copy(&self) -> (AppConfig, u64) {
        let mut current = lock_current(&self.current);
        current.since_copy.clear();
        (current.settings.clone(), current.revision)
    }
}

fn lock_current(current: &Mutex<Current>) -> std::sync::MutexGuard<'_, Current> {
    current.lock().unwrap_or_else(|error| error.into_inner())
}

fn lock_saving(saving: &Mutex<u64>) -> std::sync::MutexGuard<'_, u64> {
    saving.lock().unwrap_or_else(|error| error.into_inner())
}

fn read_with_retry(
    path: &Path,
    patience: Duration,
    elapsed: impl Fn() -> Duration,
) -> AppResult<Option<AppConfig>> {
    loop {
        match fs::read(path) {
            Ok(bytes) => return parse_settings(path, bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                log::info!("settings: none saved, using defaults");
                return Ok(None);
            }
            Err(_error) if elapsed() < patience => {
                std::thread::sleep(READ_RETRY);
            }
            Err(error) => return Err(AppError::Io(error)),
        }
    }
}

fn parse_settings(path: &Path, bytes: Vec<u8>) -> AppResult<Option<AppConfig>> {
    match serde_json::from_slice::<AppConfig>(&bytes) {
        Ok(settings) => Ok(Some(settings)),
        Err(error) => {
            log::warn!(
                "settings: {} bytes, invalid ({error}), path={}, using defaults",
                bytes.len(),
                path.display()
            );
            let bad = path.with_extension("json.bad");
            if let Err(archive_error) = fs::rename(path, &bad) {
                log::warn!(
                    "settings: failed to preserve invalid file at {}: {archive_error}",
                    bad.display()
                );
            }
            Ok(None)
        }
    }
}

fn migrate_legacy(path: &Path) {
    if path.exists() {
        return;
    }
    let Some(legacy) = legacy_path(path) else {
        return;
    };
    if !legacy.exists() {
        return;
    }

    match AppConfig::load_toml(&legacy) {
        Ok(config) => {
            if let Err(error) = write_settings(path, &config) {
                log::warn!("settings: failed to migrate {}: {error}", legacy.display());
            } else {
                log::info!(
                    "settings: migrated {} to {}",
                    legacy.display(),
                    path.display()
                );
            }
        }
        Err(error) => {
            log::warn!(
                "settings: failed to read legacy {}: {error}",
                legacy.display()
            );
        }
    }
}

fn legacy_path(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if name != "settings.json" {
        return None;
    }
    Some(path.with_file_name("config.toml"))
}

fn write_settings(path: &Path, settings: &AppConfig) -> AppResult<()> {
    settings.validate()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let value = without_defaults(
        serde_json::to_value(settings)
            .map_err(|error| AppError::config(format!("cannot serialize settings: {error}")))?,
        serde_json::to_value(AppConfig::default())
            .map_err(|error| AppError::config(format!("cannot serialize defaults: {error}")))?,
    );
    let text = serde_json::to_string_pretty(&value)
        .map_err(|error| AppError::config(format!("cannot format settings: {error}")))?;
    fs::write(path, text)?;
    Ok(())
}

fn without_defaults(value: Value, default: Value) -> Value {
    match (value, default.clone()) {
        (Value::Object(mut fields), Value::Object(defaults)) => {
            fields.retain(|key, field| match defaults.get(key) {
                Some(default) => {
                    let cleaned = without_defaults(field.clone(), default.clone());
                    if cleaned == Value::Null {
                        false
                    } else {
                        *field = cleaned;
                        true
                    }
                }
                None => true,
            });
            let cleaned = Value::Object(fields);
            if cleaned == default {
                Value::Null
            } else {
                cleaned
            }
        }
        (value, default) if value == default => Value::Null,
        (value, _) => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Theme;
    use pg_i18n::Language;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pg-config-store-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_uses_defaults() {
        let dir = scratch();
        let store = ConfigStore::load(dir.join("settings.json"));
        assert_eq!(store.get(), AppConfig::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_writes_changed_fields() {
        let dir = scratch();
        let path = dir.join("settings.json");
        let store = ConfigStore::load(path.clone());
        let change = store.change(|settings| settings.theme = Theme::Dark);
        store.save(&change).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"theme\""));
        assert!(!text.contains("\"wasdSpeed\""));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_file_is_archived() {
        let dir = scratch();
        let path = dir.join("settings.json");
        fs::write(&path, "not json").unwrap();
        let store = ConfigStore::load(path.clone());

        assert_eq!(store.get(), AppConfig::default());
        assert!(path.with_extension("json.bad").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_toml_is_migrated() {
        let dir = scratch();
        let legacy = dir.join("config.toml");
        let config = AppConfig {
            language: Language::EnUs,
            ..AppConfig::default()
        };
        config.save_toml(&legacy).unwrap();

        let store = ConfigStore::load(dir.join("settings.json"));
        assert_eq!(store.get().language, Language::EnUs);
        fs::remove_dir_all(dir).unwrap();
    }
}
