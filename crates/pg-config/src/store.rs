//! Config file storage with atomic writes and cross-platform config directory.

use std::path::PathBuf;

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
}

impl ConfigStore for FileConfigStore {
    fn load(&self) -> AppResult<AppConfig> {
        let path = self.path();
        if !path.exists() {
            let config = AppConfig::default();
            self.save(&config)?;
            return Ok(config);
        }
        let bytes = std::fs::read(&path).map_err(|error| {
            AppError::new(ErrorCode::ConfigReadFailed, "failed to read config file")
                .with_source(error)
                .with_field("path", path.display().to_string())
        })?;
        let text = String::from_utf8(bytes).map_err(|error| {
            AppError::new(
                ErrorCode::ConfigParseFailed,
                "config file is not valid UTF-8",
            )
            .with_source(error)
            .with_field("path", path.display().to_string())
        })?;
        let mut config: AppConfig = serde_json::from_str(&text).map_err(|error| {
            AppError::new(ErrorCode::ConfigParseFailed, "failed to parse config file")
                .with_source(error)
                .with_field("path", path.display().to_string())
        })?;
        if config.version != CONFIG_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "unsupported config version {} (expected {CONFIG_VERSION})",
                    config.version
                ),
            )
            .with_field("version", config.version.to_string())
            .with_field("expected_version", CONFIG_VERSION.to_string()));
        }
        config.update.normalize();
        Ok(config)
    }

    fn save(&self, config: &AppConfig) -> AppResult<()> {
        std::fs::create_dir_all(&self.directory).map_err(|error| {
            AppError::new(
                ErrorCode::ConfigWriteFailed,
                "failed to create config directory",
            )
            .with_source(error)
            .with_field("path", self.directory.display().to_string())
        })?;
        let target = self.path();
        let temporary = self.directory.join("config.json.tmp");
        let bytes = serde_json::to_vec_pretty(config).map_err(|error| {
            AppError::new(ErrorCode::ConfigWriteFailed, "failed to serialize config")
                .with_source(error)
        })?;
        std::fs::write(&temporary, bytes).map_err(|error| {
            AppError::new(ErrorCode::ConfigWriteFailed, "failed to write config file")
                .with_source(error)
                .with_field("path", temporary.display().to_string())
        })?;
        std::fs::rename(&temporary, &target).map_err(|error| {
            AppError::new(
                ErrorCode::ConfigWriteFailed,
                "failed to replace config file",
            )
            .with_source(error)
            .with_field("path", target.display().to_string())
        })?;
        Ok(())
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
    fn default_directory_is_nonempty() {
        assert!(!FileConfigStore::default_directory().as_os_str().is_empty());
    }
}
