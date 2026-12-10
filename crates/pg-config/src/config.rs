use std::{
    fs,
    path::{Path, PathBuf},
};

use pg_error::{AppError, AppResult};
use pg_i18n::Language;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub language: Language,
    pub theme: Theme,
    pub wasd_speed: f32,
    pub history_limit: usize,
    pub autosave: bool,
    #[serde(default = "default_agent_model")]
    pub agent_model: String,
}

fn default_agent_model() -> String {
    "deepseek-chat".into()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: Language::ZhCn,
            theme: Theme::Light,
            wasd_speed: 12.0,
            history_limit: 200,
            autosave: false,
            agent_model: default_agent_model(),
        }
    }
}

impl AppConfig {
    pub fn load(path: &Path) -> AppResult<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let text = fs::read_to_string(path)?;
        let config: Self = toml::from_str(&text).map_err(|error| {
            AppError::config(format!("cannot parse {}: {error}", path.display()))
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> AppResult<()> {
        self.validate()?;

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let text = toml::to_string_pretty(self)
            .map_err(|error| AppError::config(format!("cannot serialize config: {error}")))?;
        fs::write(path, text)?;
        Ok(())
    }

    pub fn to_json(&self) -> AppResult<String> {
        self.validate()?;
        serde_json::to_string_pretty(self)
            .map_err(|error| AppError::config(format!("cannot serialize config to JSON: {error}")))
    }

    pub fn from_json(text: &str) -> AppResult<Self> {
        let config: Self = serde_json::from_str(text)
            .map_err(|error| AppError::config(format!("cannot parse config JSON: {error}")))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> AppResult<()> {
        if !self.wasd_speed.is_finite() || self.wasd_speed <= 0.0 {
            return Err(AppError::config(
                "wasd_speed must be a positive finite number",
            ));
        }
        if self.history_limit == 0 {
            return Err(AppError::config("history_limit must be greater than zero"));
        }
        Ok(())
    }
}

pub fn default_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|path| path.join("prograph-rs").join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_config_path() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "prograph-rs-config-{}-{unique}.toml",
            std::process::id()
        ))
    }

    #[test]
    fn default_config_is_valid() {
        let config = AppConfig::default();
        assert!(config.validate().is_ok());
        assert_eq!(config.agent_model, "deepseek-chat");
    }

    #[test]
    fn load_missing_file_uses_default() {
        let path = temp_config_path();
        let _ = fs::remove_file(&path);

        let config = AppConfig::load(&path).unwrap();

        assert_eq!(config, AppConfig::default());
    }

    #[test]
    fn save_then_load_round_trip() {
        let path = temp_config_path();
        let config = AppConfig {
            language: Language::EnUs,
            theme: Theme::Dark,
            wasd_speed: 20.0,
            history_limit: 50,
            autosave: true,
            agent_model: default_agent_model(),
        };

        config.save(&path).unwrap();
        let loaded = AppConfig::load(&path).unwrap();

        assert_eq!(loaded, config);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn json_round_trip() {
        let config = AppConfig {
            language: Language::EnUs,
            theme: Theme::Dark,
            wasd_speed: 18.0,
            history_limit: 120,
            autosave: true,
            agent_model: default_agent_model(),
        };

        let json = config.to_json().unwrap();
        let loaded = AppConfig::from_json(&json).unwrap();

        assert_eq!(loaded, config);
    }

    #[test]
    fn invalid_config_is_rejected() {
        let config = AppConfig {
            wasd_speed: 0.0,
            ..AppConfig::default()
        };

        assert!(config.validate().is_err());
    }
}
