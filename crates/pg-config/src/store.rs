//! Config file storage with atomic writes and cross-platform config directory.

use std::{
    fs,
    io::{ErrorKind, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use pg_error::{AppError, AppResult, ErrorCode};

use crate::model::{AppConfig, CONFIG_VERSION};

pub trait ConfigStore {
    fn load(&self) -> AppResult<AppConfig>;
    fn save(&self, config: &AppConfig) -> AppResult<()>;
    fn path(&self) -> PathBuf;
}

#[derive(Debug, Clone)]
pub struct FileConfigStore {
    directory: PathBuf,
}

impl FileConfigStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    /// Resolve the config directory: GRAPHITE_CONFIG_DIR > platform default.
    pub fn default_directory() -> PathBuf {
        if let Ok(path) = std::env::var("GRAPHITE_CONFIG_DIR")
            && !path.is_empty()
        {
            return PathBuf::from(path);
        }
        #[cfg(windows)]
        {
            if let Ok(appdata) = std::env::var("APPDATA") {
                return PathBuf::from(appdata).join("graphite");
            }
        }
        #[cfg(not(windows))]
        {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home).join(".config").join("graphite");
            }
        }
        PathBuf::from(".graphite")
    }

    pub fn with_default_directory() -> Self {
        Self::new(Self::default_directory())
    }

    fn read_existing(&self) -> AppResult<Option<Vec<u8>>> {
        let path = self.path();
        let read_error = |error| {
            AppError::new(ErrorCode::ConfigReadFailed, "failed to read config file")
                .with_source(error)
                .with_field("path", path.display().to_string())
        };
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(read_error(e)),
            Ok(meta) if !meta.is_file() => Err(read_error(std::io::Error::other(
                "expected a regular config file",
            ))),
            Ok(_) => fs::read(path.as_path()).map(Some).map_err(read_error),
        }
    }

    fn parse(&self, bytes: &[u8]) -> AppResult<AppConfig> {
        let path = self.path();
        let text = std::str::from_utf8(bytes).map_err(|error| {
            AppError::new(
                ErrorCode::ConfigParseFailed,
                "config file is not valid UTF-8",
            )
            .with_source(error)
            .with_field("path", path.display().to_string())
        })?;
        let mut value: serde_json::Value = serde_json::from_str(text).map_err(|error| {
            AppError::new(ErrorCode::ConfigParseFailed, "failed to parse config file")
                .with_source(error)
                .with_field("path", path.display().to_string())
        })?;
        // Older builds persisted `ai.max_steps`; the dsh-style loop has no
        // built-in step budget so drop the retired key on read.
        if let Some(ai) = value
            .get_mut("ai")
            .and_then(serde_json::Value::as_object_mut)
        {
            ai.remove("max_steps");
        }
        let mut config: AppConfig = serde_json::from_value(value).map_err(|error| {
            AppError::new(ErrorCode::ConfigParseFailed, "failed to parse config file")
                .with_source(error)
                .with_field("path", path.display().to_string())
        })?;
        Self::check_version(config.version)?;
        config.update.normalize();
        Ok(config)
    }

    fn check_version(version: u32) -> AppResult<()> {
        if version != CONFIG_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!("unsupported config version {version} (expected {CONFIG_VERSION})"),
            )
            .with_field("version", version.to_string())
            .with_field("expected_version", CONFIG_VERSION.to_string()));
        }
        Ok(())
    }

    fn publish(&self, config: &AppConfig, original: Option<&[u8]>) -> AppResult<()> {
        Self::check_version(config.version)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let target = self.path();
        let write_error = |e| {
            AppError::new(ErrorCode::ConfigWriteFailed, "failed to write config file")
                .with_source(e)
                .with_field("path", target.display().to_string())
        };
        let bytes = serde_json::to_vec_pretty(config).map_err(|error| {
            AppError::new(ErrorCode::ConfigWriteFailed, "failed to serialize config")
                .with_source(error)
        })?;
        fs::create_dir_all(&self.directory).map_err(write_error)?;
        let temporary = self.directory.join(format!(
            ".config-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = fs::File::create_new(&temporary).map_err(write_error)?;
        let result = (|| {
            let written = file.write_all(&bytes).and_then(|()| file.sync_all());
            drop(file);
            written.map_err(write_error)?;
            if let Some(previous) = original {
                if self.read_existing()?.as_deref() != Some(previous) {
                    return Err(AppError::new(
                        ErrorCode::StaleData,
                        "config changed while saving",
                    ));
                }
                fs::rename(&temporary, &target).map_err(write_error)
            } else {
                fs::hard_link(&temporary, &target).map_err(write_error)
            }
        })();
        if result.is_err() || original.is_none() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

impl ConfigStore for FileConfigStore {
    fn load(&self) -> AppResult<AppConfig> {
        if let Some(bytes) = self.read_existing()? {
            return self.parse(&bytes);
        }
        let config = AppConfig::default();
        self.publish(&config, None)?;
        Ok(config)
    }

    fn save(&self, config: &AppConfig) -> AppResult<()> {
        let original = self.read_existing()?;
        if let Some(bytes) = &original {
            self.parse(bytes)?;
        }
        self.publish(config, original.as_deref())
    }

    fn path(&self) -> PathBuf {
        self.directory.join("config.json")
    }
}

/// Load, mutate and save in one step.
pub fn update<F>(store: &impl ConfigStore, change: F) -> AppResult<AppConfig>
where
    F: FnOnce(&mut AppConfig),
{
    let mut config = store.load()?;
    change(&mut config);
    config.update.normalize();
    store.save(&config)?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_creates_default_and_round_trips() {
        let root =
            std::env::temp_dir().join(format!("graphite-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = FileConfigStore::new(&root);

        let config = store.load().unwrap();
        assert_eq!(config, AppConfig::default());
        assert!(store.path().exists());

        let updated = update(&store, |config| config.appearance.theme = "light".into()).unwrap();
        assert_eq!(updated.appearance.theme, "light");
        assert_eq!(store.load().unwrap().appearance.theme, "light");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn update_policy_is_normalized_at_the_boundary() {
        let root = std::env::temp_dir().join(format!(
            "graphite-config-update-policy-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("config.json"),
            r#"{"version":1,"update":{"auto_install":true}}"#,
        )
        .unwrap();
        let store = FileConfigStore::new(&root);
        let loaded = store.load().unwrap();
        assert!(loaded.update.auto_install);
        assert!(loaded.update.auto_download);
        assert!(loaded.update.auto_check);

        let updated = update(&store, |config| {
            config.update.auto_install = false;
            config.update.auto_download = false;
        })
        .unwrap();
        assert!(!updated.update.auto_download);
        assert!(!updated.update.auto_install);
        assert!(updated.update.auto_check);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_max_steps_key_is_dropped_on_load() {
        let root = std::env::temp_dir().join(format!(
            "graphite-config-legacy-max-steps-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("config.json"),
            r#"{"version":1,"appearance":{"theme":"light"},"ai":{"model":"custom","max_steps":8}}"#,
        )
        .unwrap();
        let store = FileConfigStore::new(&root);
        let loaded = store.load().unwrap();
        assert_eq!(loaded.appearance.theme, "light");
        assert_eq!(loaded.ai.model, "custom");
        let bytes = std::fs::read_to_string(store.path()).unwrap();
        store.save(&loaded).unwrap();
        let saved = std::fs::read_to_string(store.path()).unwrap();
        assert!(bytes.contains("max_steps"));
        assert!(!saved.contains("max_steps"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_version_is_rejected() {
        let root =
            std::env::temp_dir().join(format!("graphite-config-version-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.json"), r#"{"version":999}"#).unwrap();
        let store = FileConfigStore::new(&root);
        let error = store.load().unwrap_err();
        assert_eq!(error.code, ErrorCode::ProjectVersionUnsupported);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unreadable_or_invalid_original_survives_fallback_save() {
        let root =
            std::env::temp_dir().join(format!("graphite-config-guard-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let store = FileConfigStore::new(&root);
        for (bytes, code) in [
            (&b"{"[..], ErrorCode::ConfigParseFailed),
            (&br#"{}"#[..], ErrorCode::ConfigParseFailed),
            (
                &br#"{"version":0}"#[..],
                ErrorCode::ProjectVersionUnsupported,
            ),
            (
                &br#"{"version":1,"future":true}"#[..],
                ErrorCode::ConfigParseFailed,
            ),
            (
                &br#"{"version":1,"editor":{"future":true}}"#[..],
                ErrorCode::ConfigParseFailed,
            ),
            (&b"\xff"[..], ErrorCode::ConfigParseFailed),
            (
                &br#"{"version":999}"#[..],
                ErrorCode::ProjectVersionUnsupported,
            ),
        ] {
            std::fs::write(store.path(), bytes).unwrap();
            assert_eq!(store.load().unwrap_err().code, code);
            assert_eq!(store.save(&AppConfig::default()).unwrap_err().code, code);
            assert_eq!(std::fs::read(store.path()).unwrap(), bytes);
        }
        std::fs::remove_file(store.path()).unwrap();
        std::fs::create_dir(store.path()).unwrap();
        assert_eq!(store.load().unwrap_err().code, ErrorCode::ConfigReadFailed);
        assert_eq!(
            store.save(&AppConfig::default()).unwrap_err().code,
            ErrorCode::ConfigReadFailed
        );
        assert!(store.path().is_dir());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn strict_save_rejects_unsupported_input_for_missing_and_existing_files() {
        let root = std::env::temp_dir().join(format!("version-write-{}", std::process::id()));
        let store = FileConfigStore::new(&root);
        for version in [0, CONFIG_VERSION + 1] {
            let invalid = AppConfig {
                version,
                ..Default::default()
            };
            assert_eq!(
                store.save(&invalid).unwrap_err().code,
                ErrorCode::ProjectVersionUnsupported
            );
            assert!(!store.path().exists());
        }
        let config = store.load().unwrap();
        let bytes = fs::read(store.path()).unwrap();
        let invalid = AppConfig {
            version: 0,
            ..config
        };
        assert!(store.save(&invalid).is_err());
        assert_eq!(fs::read(store.path()).unwrap(), bytes);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn default_directory_is_nonempty() {
        assert!(!FileConfigStore::default_directory().as_os_str().is_empty());
    }
}
