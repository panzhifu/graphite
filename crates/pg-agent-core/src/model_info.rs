//! Model metadata lookup from the configured provider's model list endpoint.
//!
//! Context windows are owned by the model route, not by hand-edited settings.
//! The lookup is best-effort: endpoints that omit capacity metadata return
//! `None` and callers fall back to [`DEFAULT_CONTEXT_WINDOW`].

use std::time::Duration;

use serde_json::Value;

use crate::{AgentError, AgentResult, provider::ModelProviderConfig};

pub const DEFAULT_CONTEXT_WINDOW: usize = 128_000;
pub const MIN_CONTEXT_WINDOW: usize = 1_024;

/// Capacity metadata declared by a provider/model route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelContextInfo {
    pub context_window: usize,
    pub max_output_tokens: Option<usize>,
}

const MODELS_TIMEOUT: Duration = Duration::from_secs(5);
const ANTHROPIC_VERSION: &str = "2023-06-01";

const MAX_OUTPUT_KEYS: [&str; 6] = [
    "max_output_tokens",
    "maxTokens",
    "defaultMaxTokens",
    "max_completion_tokens",
    "max_output",
    "outputTokenLimit",
];

const WINDOW_KEYS: [&str; 11] = [
    "context_window",
    "context_length",
    "max_input_tokens",
    "max_context_length",
    "max_context_tokens",
    "max_input_length",
    "contextWindow",
    "contextLength",
    "maxInputTokens",
    "inputTokenLimit",
    "input_token_limit",
];

fn normalized_api(config: &ModelProviderConfig) -> String {
    let api = config.api.trim().to_ascii_lowercase();
    if api.is_empty() {
        "openai-completions".to_owned()
    } else {
        api
    }
}

pub(crate) fn models_url(config: &ModelProviderConfig) -> String {
    let base = config.base_url.trim().trim_end_matches('/');
    match normalized_api(config).as_str() {
        "openai-completions" => {
            let base = base.strip_suffix("/chat/completions").unwrap_or(base);
            if base.ends_with("/models") || base.ends_with("/v1") {
                if base.ends_with("/models") {
                    base.to_owned()
                } else {
                    format!("{base}/models")
                }
            } else if config.provider.trim().eq_ignore_ascii_case("deepseek") {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            }
        }
        "openai-responses" => {
            let base = base.strip_suffix("/responses").unwrap_or(base);
            if base.ends_with("/models") {
                base.to_owned()
            } else if base.ends_with("/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            }
        }
        "anthropic-messages" => {
            let base = base
                .strip_suffix("/v1/messages")
                .or_else(|| base.strip_suffix("/messages"))
                .unwrap_or(base);
            if base.ends_with("/models") {
                base.to_owned()
            } else if base.ends_with("/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            }
        }
        "google-generative-ai" => {
            let base = if base.ends_with("/models") {
                base
            } else if let Some(index) = base.rfind("/models/") {
                &base[..index]
            } else {
                base
            };
            if base.ends_with("/models") {
                base.to_owned()
            } else {
                format!("{base}/models")
            }
        }
        _ => format!("{base}/models"),
    }
}

fn parse_window(value: &Value) -> Option<usize> {
    let raw = match value {
        Value::Number(number) => number.as_u64()?,
        Value::String(text) => text.trim().parse::<u64>().ok()?,
        _ => return None,
    };
    let window = usize::try_from(raw).ok()?;
    (window >= MIN_CONTEXT_WINDOW).then_some(window)
}

fn lookup_window(value: &Value) -> Option<usize> {
    let object = value.as_object()?;
    for key in WINDOW_KEYS {
        if let Some(window) = object.get(key).and_then(parse_window) {
            return Some(window);
        }
    }
    for child in object.values() {
        if child.is_object()
            && let Some(window) = lookup_window(child)
        {
            return Some(window);
        }
    }
    None
}

pub(crate) fn extract_model_context_info(body: &Value, model: &str) -> Option<ModelContextInfo> {
    let entries = body
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| body.get("models").and_then(Value::as_array))?;
    let wanted = model.trim();
    let wanted = wanted.strip_prefix("models/").unwrap_or(wanted);
    entries.iter().find_map(|entry| {
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .or_else(|| entry.get("name").and_then(Value::as_str))?
            .trim();
        let id = id.strip_prefix("models/").unwrap_or(id);
        if id != wanted {
            return None;
        }
        let context_window = lookup_window(entry)?;
        Some(ModelContextInfo {
            context_window,
            max_output_tokens: lookup_output_limit(entry),
        })
    })
}

#[cfg(test)]
pub(crate) fn extract_context_window(body: &Value, model: &str) -> Option<usize> {
    extract_model_context_info(body, model).map(|info| info.context_window)
}

fn lookup_output_limit(value: &Value) -> Option<usize> {
    let object = value.as_object()?;
    for key in MAX_OUTPUT_KEYS {
        if let Some(limit) = object.get(key).and_then(parse_window) {
            return Some(limit);
        }
    }
    for child in object.values() {
        if child.is_object()
            && let Some(limit) = lookup_output_limit(child)
        {
            return Some(limit);
        }
    }
    None
}

/// Read the configured model's declared context window from its provider's
/// model list endpoint. Returns `Ok(None)` when the model is absent or the
/// endpoint does not advertise capacity metadata.
pub fn resolve_model_context_window(config: &ModelProviderConfig) -> AgentResult<Option<usize>> {
    Ok(resolve_model_context_info(config)?.map(|info| info.context_window))
}

/// Resolve both the context window and output reservation declared by the
/// provider's model list endpoint.
pub fn resolve_model_context_info(
    config: &ModelProviderConfig,
) -> AgentResult<Option<ModelContextInfo>> {
    if config.model.trim().is_empty() {
        return Err(AgentError::InvalidArguments(
            "model must not be empty".into(),
        ));
    }
    let api = normalized_api(config);
    let mut request = ureq::get(&models_url(config))
        .timeout(MODELS_TIMEOUT)
        .set("Accept", "application/json");
    match api.as_str() {
        "anthropic-messages" => {
            if let Some(key) = config
                .api_key
                .as_deref()
                .filter(|key| !key.trim().is_empty())
            {
                request = request.set("x-api-key", key);
            }
            request = request.set("anthropic-version", ANTHROPIC_VERSION);
        }
        "google-generative-ai" => {
            if let Some(key) = config
                .api_key
                .as_deref()
                .filter(|key| !key.trim().is_empty())
            {
                request = request.set("x-goog-api-key", key);
            }
        }
        _ => {
            if let Some(key) = config
                .api_key
                .as_deref()
                .filter(|key| !key.trim().is_empty())
            {
                request = request.set("Authorization", &format!("Bearer {key}"));
            }
        }
    }
    let response = request
        .call()
        .map_err(|error| AgentError::Http(error.to_string()))?;
    let body = response
        .into_string()
        .map_err(|error| AgentError::Http(error.to_string()))?;
    let body: Value = serde_json::from_str(&body)?;
    Ok(extract_model_context_info(&body, &config.model))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    fn config(provider: &str, api: &str, base_url: &str, model: &str) -> ModelProviderConfig {
        ModelProviderConfig {
            provider: provider.into(),
            api: api.into(),
            api_key: None,
            base_url: base_url.into(),
            model: model.into(),
        }
    }

    #[test]
    fn builds_models_urls_for_each_protocol() {
        assert_eq!(
            models_url(&config(
                "openai-compatible",
                "openai-completions",
                "http://127.0.0.1:3425/v1",
                "m"
            )),
            "http://127.0.0.1:3425/v1/models"
        );
        assert_eq!(
            models_url(&config(
                "openai",
                "openai-responses",
                "https://api.openai.com/v1/responses",
                "m"
            )),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            models_url(&config(
                "anthropic",
                "anthropic-messages",
                "https://api.anthropic.com",
                "m"
            )),
            "https://api.anthropic.com/v1/models"
        );
        assert_eq!(
            models_url(&config(
                "google",
                "google-generative-ai",
                "https://generativelanguage.googleapis.com/v1beta",
                "gemini"
            )),
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        assert_eq!(
            models_url(&config(
                "deepseek",
                "openai-completions",
                "https://api.deepseek.com",
                "deepseek-chat"
            )),
            "https://api.deepseek.com/models"
        );
    }

    #[test]
    fn extracts_window_from_openai_anthropic_and_google_metadata() {
        let magpie = serde_json::json!({
            "data": [
                {"id": "other", "context_window": 8_000},
                {"id": "qwenwork/deepseek-flash", "context_window": 1_000_000}
            ]
        });
        assert_eq!(
            extract_context_window(&magpie, "qwenwork/deepseek-flash"),
            Some(1_000_000)
        );
        assert_eq!(extract_context_window(&magpie, "missing"), None);

        let anthropic = serde_json::json!({
            "data": [{"id": "claude-sonnet", "max_input_tokens": 200_000}]
        });
        assert_eq!(
            extract_context_window(&anthropic, "claude-sonnet"),
            Some(200_000)
        );

        let google = serde_json::json!({
            "models": [{"name": "models/gemini-test", "inputTokenLimit": 1_048_576}]
        });
        assert_eq!(
            extract_context_window(&google, "gemini-test"),
            Some(1_048_576)
        );
    }

    #[test]
    fn fetches_context_window_from_a_local_model_endpoint() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 2048];
            let read = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]);
            assert!(request.starts_with("GET /v1/models "));
            let body = r#"{"data":[{"id":"test-model","context_window":524288}]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let mut cfg = config(
            "openai-compatible",
            "openai-completions",
            &format!("http://{address}/v1"),
            "test-model",
        );
        cfg.api_key = Some("sk-test".into());
        assert_eq!(resolve_model_context_window(&cfg).unwrap(), Some(524_288));
        server.join().unwrap();
    }
    #[test]
    fn extracts_max_output_tokens_from_model_metadata() {
        let body = serde_json::json!({
            "data": [{
                "id": "qwenwork/deepseek-flash",
                "context_window": 1_000_000,
                "max_output_tokens": 32_768
            }]
        });
        let info = extract_model_context_info(&body, "qwenwork/deepseek-flash").unwrap();
        assert_eq!(info.context_window, 1_000_000);
        assert_eq!(info.max_output_tokens, Some(32_768));
    }
}
