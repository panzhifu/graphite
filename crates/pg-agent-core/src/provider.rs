//! Provider-name to adapter mapping used by config-driven callers.

use crate::{
    deepseek::{DeepSeekAdapter, DeepSeekConfig},
    error::{AgentError, AgentResult},
    loop_engine::ModelAdapter,
    openai_compatible::{OpenAiCompatibleAdapter, OpenAiCompatibleConfig},
};

#[derive(Debug, Clone, PartialEq)]
pub struct ModelProviderConfig {
    pub provider: String,
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
}

impl ModelProviderConfig {
    pub fn into_adapter(self) -> AgentResult<Box<dyn ModelAdapter>> {
        match self.provider.trim().to_ascii_lowercase().as_str() {
            "deepseek" => {
                let api_key = self.api_key.ok_or(AgentError::MissingApiKey)?;
                Ok(Box::new(DeepSeekAdapter::new(DeepSeekConfig {
                    api_key,
                    base_url: self.base_url,
                    model: self.model,
                })))
            }
            "openai-compatible" => Ok(Box::new(OpenAiCompatibleAdapter::new(
                OpenAiCompatibleConfig {
                    api_key: self.api_key,
                    base_url: self.base_url,
                    model: self.model,
                    thinking_disabled: false,
                },
            ))),
            "ollama" => Ok(Box::new(OpenAiCompatibleAdapter::new(
                OpenAiCompatibleConfig {
                    api_key: None,
                    base_url: self.base_url,
                    model: self.model,
                    thinking_disabled: false,
                },
            ))),
            other => Err(AgentError::InvalidArguments(format!(
                "unknown model provider: {other}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(provider: &str) -> ModelProviderConfig {
        ModelProviderConfig {
            provider: provider.into(),
            api_key: Some("sk-test".into()),
            base_url: "http://localhost:11434".into(),
            model: "test-model".into(),
        }
    }

    #[test]
    fn maps_deepseek() {
        let adapter = config("deepseek").into_adapter().unwrap();
        assert_eq!(adapter.name(), "deepseek");
    }

    #[test]
    fn maps_openai_compatible() {
        let adapter = config("openai-compatible").into_adapter().unwrap();
        assert_eq!(adapter.name(), "openai-compatible");
    }

    #[test]
    fn ollama_drops_api_key() {
        let adapter = config("OLLAMA").into_adapter().unwrap();
        assert_eq!(adapter.name(), "openai-compatible");
    }

    #[test]
    fn rejects_unknown_provider_and_missing_key() {
        assert!(matches!(
            config("mystery").into_adapter(),
            Err(AgentError::InvalidArguments(_))
        ));
        let mut cfg = config("deepseek");
        cfg.api_key = None;
        assert!(matches!(cfg.into_adapter(), Err(AgentError::MissingApiKey)));
    }
}
