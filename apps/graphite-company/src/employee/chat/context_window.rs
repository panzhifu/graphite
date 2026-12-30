//! Per-process cache of model context metadata.
//!
//! The provider `/models` endpoint is queried once per distinct
//! provider/api/base_url/model route; successful answers (including a
//! definitive "not declared") are reused for later turns.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use pg_agent_core::{
    AgentResult, DEFAULT_CONTEXT_WINDOW, MIN_CONTEXT_WINDOW, ModelContextInfo, ModelProviderConfig,
    resolve_model_context_info,
};

#[derive(Clone, Default)]
pub(crate) struct ContextWindowCache {
    entries: Arc<Mutex<HashMap<String, Option<ModelContextInfo>>>>,
}

fn cache_key(config: &ModelProviderConfig) -> String {
    format!(
        "{}\n{}\n{}\n{}",
        config.provider.trim().to_ascii_lowercase(),
        config.api.trim().to_ascii_lowercase(),
        config.base_url.trim().trim_end_matches('/'),
        config.model.trim()
    )
}

fn default_info() -> ModelContextInfo {
    ModelContextInfo {
        context_window: DEFAULT_CONTEXT_WINDOW.max(MIN_CONTEXT_WINDOW),
        max_output_tokens: None,
        reasoning: None,
        reasoning_levels: Vec::new(),
    }
}

impl ContextWindowCache {
    pub(crate) fn resolve(&self, config: &ModelProviderConfig) -> ModelContextInfo {
        self.resolve_with(config, resolve_model_context_info)
    }

    /// Return cached metadata without triggering a network request.
    pub(crate) fn peek(&self, config: &ModelProviderConfig) -> Option<ModelContextInfo> {
        let key = cache_key(config);
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&key)
            .cloned()
            .flatten()
    }

    fn resolve_with<F>(&self, config: &ModelProviderConfig, fetch: F) -> ModelContextInfo
    where
        F: FnOnce(&ModelProviderConfig) -> AgentResult<Option<ModelContextInfo>>,
    {
        let key = cache_key(config);
        if let Some(cached) = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&key)
            .cloned()
        {
            return cached
                .map(|mut info| {
                    info.context_window = info.context_window.max(MIN_CONTEXT_WINDOW);
                    info
                })
                .unwrap_or_else(default_info);
        }
        match fetch(config) {
            Ok(value) => {
                self.entries
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(key, value.clone());
                value
                    .map(|mut info| {
                        info.context_window = info.context_window.max(MIN_CONTEXT_WINDOW);
                        info
                    })
                    .unwrap_or_else(default_info)
            }
            Err(error) => {
                log::warn!(
                    target: "employee.chat",
                    "failed to resolve context metadata for {}: {error}",
                    config.model
                );
                default_info()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_core::AgentError;

    fn config(model: &str) -> ModelProviderConfig {
        ModelProviderConfig {
            provider: "openai-compatible".into(),
            api: "openai-completions".into(),
            api_key: None,
            base_url: "http://127.0.0.1:3425/v1".into(),
            model: model.into(),
            reasoning_effort: None,
        }
    }

    fn info(window: usize, output: Option<usize>) -> ModelContextInfo {
        ModelContextInfo {
            context_window: window,
            max_output_tokens: output,
            reasoning: None,
            reasoning_levels: Vec::new(),
        }
    }

    #[test]
    fn caches_success_and_missing_capacity_per_model_route() {
        let cache = ContextWindowCache::default();
        let mut calls = 0;
        let first = cache.resolve_with(&config("a"), |_| {
            calls += 1;
            Ok(Some(info(1_000_000, Some(32_768))))
        });
        let second = cache.resolve_with(&config("a"), |_| {
            calls += 1;
            Ok(Some(info(8_000, None)))
        });
        assert_eq!(first.context_window, 1_000_000);
        assert_eq!(first.max_output_tokens, Some(32_768));
        assert_eq!(second, first);
        assert_eq!(calls, 1);

        let missing = cache.resolve_with(&config("b"), |_| {
            calls += 1;
            Ok(None)
        });
        let missing_again = cache.resolve_with(&config("b"), |_| {
            calls += 1;
            Ok(None)
        });
        assert_eq!(missing.context_window, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(missing_again, missing);
        assert_eq!(calls, 2);

        let changed = cache.resolve_with(&config("c"), |_| {
            calls += 1;
            Ok(Some(info(262_144, Some(16_384))))
        });
        assert_eq!(changed.context_window, 262_144);
        assert_eq!(changed.max_output_tokens, Some(16_384));
        assert_eq!(calls, 3);
    }

    #[test]
    fn failures_fall_back_without_caching() {
        let cache = ContextWindowCache::default();
        let mut calls = 0;
        let first = cache.resolve_with(&config("a"), |_| {
            calls += 1;
            Err(AgentError::Http("offline".into()))
        });
        let second = cache.resolve_with(&config("a"), |_| {
            calls += 1;
            Ok(Some(info(500_000, None)))
        });
        assert_eq!(first.context_window, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(second.context_window, 500_000);
        assert_eq!(calls, 2);
    }
}
