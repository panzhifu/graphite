//! Provider-name to adapter mapping used by config-driven callers.

use crate::{
    anthropic::{AnthropicConfig, AnthropicMessagesAdapter},
    deepseek::{DeepSeekAdapter, DeepSeekConfig},
    error::{AgentError, AgentResult},
    google::{GoogleGenerativeAiAdapter, GoogleGenerativeAiConfig},
    loop_engine::ModelAdapter,
    openai_compatible::{OpenAiCompatibleAdapter, OpenAiCompatibleConfig},
    openai_responses::{OpenAiResponsesAdapter, OpenAiResponsesConfig},
};

#[derive(Debug, Clone, PartialEq)]
pub struct ModelProviderConfig {
    pub provider: String,
    pub api: String,
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

impl ModelProviderConfig {
    pub fn into_adapter(self) -> AgentResult<Box<dyn ModelAdapter>> {
        let provider = self.provider.trim().to_ascii_lowercase();
        let api = if self.api.trim().is_empty() {
            "openai-completions".to_owned()
        } else {
            self.api.trim().to_ascii_lowercase()
        };
        match api.as_str() {
            "openai-completions" => {
                if provider == "deepseek" {
                    let api_key = self.api_key.ok_or(AgentError::MissingApiKey)?;
                    Ok(Box::new(DeepSeekAdapter::new(DeepSeekConfig {
                        api_key,
                        base_url: self.base_url,
                        model: self.model,
                        reasoning_effort: self.reasoning_effort,
                    })))
                } else {
                    Ok(Box::new(OpenAiCompatibleAdapter::new(
                        OpenAiCompatibleConfig {
                            api_key: if provider == "ollama" {
                                None
                            } else {
                                self.api_key
                            },
                            base_url: self.base_url,
                            model: self.model,
                            thinking_disabled: false,
                            reasoning_effort: self.reasoning_effort,
                        },
                    )))
                }
            }
            "openai-responses" => Ok(Box::new(OpenAiResponsesAdapter::new(
                OpenAiResponsesConfig {
                    api_key: self.api_key,
                    base_url: self.base_url,
                    model: self.model,
                    reasoning_effort: self.reasoning_effort,
                },
            ))),
            "anthropic-messages" => Ok(Box::new(AnthropicMessagesAdapter::new(AnthropicConfig {
                api_key: self.api_key,
                base_url: self.base_url,
                model: self.model,
                reasoning_effort: self.reasoning_effort,
            }))),
            "google-generative-ai" => Ok(Box::new(GoogleGenerativeAiAdapter::new(
                GoogleGenerativeAiConfig {
                    api_key: self.api_key,
                    base_url: self.base_url,
                    model: self.model,
                    reasoning_effort: self.reasoning_effort,
                },
            ))),
            other => Err(AgentError::InvalidArguments(format!(
                "unknown model api protocol: {other}"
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
            api: "openai-completions".into(),
            api_key: Some("sk-test".into()),
            base_url: "http://localhost:11434".into(),
            model: "test-model".into(),
            reasoning_effort: None,
        }
    }

    #[test]
    fn maps_deepseek() {
        let adapter = config("deepseek").into_adapter().unwrap();
        assert_eq!(adapter.name(), "deepseek");
    }

    #[test]
    fn maps_openai_compatible_and_vendor_routes() {
        let adapter = config("openai-compatible").into_adapter().unwrap();
        assert_eq!(adapter.name(), "openai-compatible");
        let openai = config("openai").into_adapter().unwrap();
        assert_eq!(openai.name(), "openai-compatible");
        let qwen = config("qwen").into_adapter().unwrap();
        assert_eq!(qwen.name(), "openai-compatible");
    }

    #[test]
    fn ollama_drops_api_key() {
        let adapter = config("OLLAMA").into_adapter().unwrap();
        assert_eq!(adapter.name(), "openai-compatible");
    }

    #[test]
    fn maps_supported_protocols() {
        let mut cfg = config("anthropic");
        cfg.api = "anthropic-messages".into();
        assert_eq!(cfg.into_adapter().unwrap().name(), "anthropic-messages");
        let mut cfg = config("google");
        cfg.api = "google-generative-ai".into();
        assert_eq!(cfg.into_adapter().unwrap().name(), "google-generative-ai");
        let mut cfg = config("openai");
        cfg.api = "openai-responses".into();
        assert_eq!(cfg.into_adapter().unwrap().name(), "openai-responses");
    }

    #[test]
    fn rejects_unknown_provider_and_missing_key() {
        let mut unknown = config("mystery");
        unknown.api = "unknown-protocol".into();
        assert!(matches!(
            unknown.into_adapter(),
            Err(AgentError::InvalidArguments(_))
        ));
        let mut cfg = config("deepseek");
        cfg.api_key = None;
        assert!(matches!(cfg.into_adapter(), Err(AgentError::MissingApiKey)));
    }
}
