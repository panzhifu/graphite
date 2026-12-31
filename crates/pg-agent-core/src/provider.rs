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
            "openai-responses" => {
                let remote_compaction =
                    supports_remote_responses_compaction(&provider, &self.base_url);
                Ok(Box::new(OpenAiResponsesAdapter::new(
                    OpenAiResponsesConfig {
                        api_key: self.api_key,
                        base_url: self.base_url,
                        model: self.model,
                        reasoning_effort: self.reasoning_effort,
                        remote_compaction,
                    },
                )))
            }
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

/// Whether a Responses endpoint belongs to a backend that implements the
/// provider-side compaction protocol (`compaction_trigger` + opaque checkpoint).
/// Mirrors Codex's defaults: OpenAI and Azure are enabled; Bedrock and Vertex
/// Responses endpoints are also recognized by provider name or endpoint host.
fn supports_remote_responses_compaction(provider: &str, base_url: &str) -> bool {
    let provider = provider.trim().to_ascii_lowercase();
    let url = base_url.trim().to_ascii_lowercase();
    provider == "openai"
        || provider.contains("azure")
        || provider.contains("bedrock")
        || provider.contains("vertex")
        || provider == "gcp"
        || provider.contains("google-cloud")
        || url.contains("api.openai.com")
        || url.contains("openai.azure.")
        || url.contains("cognitiveservices.azure.")
        || url.contains("aoai.azure.")
        || url.contains("azure-api.")
        || url.contains("azurefd.")
        || url.contains("windows.net/openai")
        || url.contains("bedrock-mantle.")
        || url.contains("bedrock-runtime.")
        || url.contains("aiplatform.googleapis.com")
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
    fn responses_remote_compaction_matches_supported_backends() {
        assert!(supports_remote_responses_compaction(
            "openai",
            "https://api.openai.com/v1"
        ));
        assert!(supports_remote_responses_compaction(
            "openai-compatible",
            "https://api.openai.com/v1"
        ));
        assert!(supports_remote_responses_compaction(
            "openai-compatible",
            "https://my-resource.openai.azure.com/openai/v1"
        ));
        assert!(supports_remote_responses_compaction(
            "openai-compatible",
            "https://bedrock-mantle.us-east-1.api.aws/openai/v1"
        ));
        assert!(supports_remote_responses_compaction(
            "openai-compatible",
            "https://aiplatform.googleapis.com/v1/projects/p/locations/global/publishers/openai/v1"
        ));
        assert!(supports_remote_responses_compaction("bedrock", ""));
        assert!(supports_remote_responses_compaction("vertex", ""));
        assert!(supports_remote_responses_compaction("azure", ""));
        assert!(!supports_remote_responses_compaction(
            "openrouter",
            "https://openrouter.ai/api/v1"
        ));

        let mut responses = config("openai");
        responses.api = "openai-responses".into();
        assert!(
            responses
                .into_adapter()
                .unwrap()
                .supports_remote_compaction()
        );

        let mut generic = config("openrouter");
        generic.api = "openai-responses".into();
        assert!(!generic.into_adapter().unwrap().supports_remote_compaction());

        let mut completions = config("openai");
        completions.api = "openai-completions".into();
        assert!(
            !completions
                .into_adapter()
                .unwrap()
                .supports_remote_compaction()
        );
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
