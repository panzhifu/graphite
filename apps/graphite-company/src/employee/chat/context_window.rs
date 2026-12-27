//! Per-process cache of model context windows.
//!
//! The provider `/models` endpoint is queried once per distinct
//! provider/api/base_url/model route; successful answers (including a
//! definitive "not declared") are reused for later turns.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use pg_agent_core::{
    AgentResult, DEFAULT_CONTEXT_WINDOW, MIN_CONTEXT_WINDOW, ModelProviderConfig,
    resolve_model_context_window,
};

#[derive(Clone, Default)]
pub(crate) struct ContextWindowCache {
    entries: Arc<Mutex<HashMap<String, Option<usize>>>>,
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

impl ContextWindowCache {
    pub(super) fn resolve(&self, config: &ModelProviderConfig) -> usize {
        self.resolve_with(config, resolve_model_context_window)
    }

    fn resolve_with<F>(&self, config: &ModelProviderConfig, fetch: F) -> usize
    where
        F: FnOnce(&ModelProviderConfig) -> AgentResult<Option<usize>>,
    {
        let key = cache_key(config);
        if let Some(cached) = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&key)
            .copied()
        {
            return cached
                .unwrap_or(DEFAULT_CONTEXT_WINDOW)
                .max(MIN_CONTEXT_WINDOW);
        }
        match fetch(config) {
            Ok(value) => {
                self.entries
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(key, value);
                value
                    .unwrap_or(DEFAULT_CONTEXT_WINDOW)
                    .max(MIN_CONTEXT_WINDOW)
            }
            Err(error) => {
                log::warn!(
                    target: "employee.chat",
                    "failed to resolve context window for {}: {error}",
                    config.model
                );
                DEFAULT_CONTEXT_WINDOW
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
        }
    }

    #[test]
    fn caches_success_and_missing_capacity_per_model_route() {
        let cache = ContextWindowCache::default();
        let mut calls = 0;
        let first = cache.resolve_with(&config("a"), |_| {
            calls += 1;
            Ok(Some(1_000_000))
        });
        let second = cache.resolve_with(&config("a"), |_| {
            calls += 1;
            Ok(Some(8_000))
        });
        assert_eq!(first, 1_000_000);
        assert_eq!(second, 1_000_000);
        assert_eq!(calls, 1);

        let missing = cache.resolve_with(&config("b"), |_| {
            calls += 1;
            Ok(None)
        });
        let missing_again = cache.resolve_with(&config("b"), |_| {
            calls += 1;
            Ok(None)
        });
        assert_eq!(missing, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(missing_again, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(calls, 2);

        let changed = cache.resolve_with(&config("c"), |_| {
            calls += 1;
            Ok(Some(262_144))
        });
        assert_eq!(changed, 262_144);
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
            Ok(Some(500_000))
        });
        assert_eq!(first, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(second, 500_000);
        assert_eq!(calls, 2);
    }
}
