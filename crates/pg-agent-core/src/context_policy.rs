//! Adaptive context budget resolution.
//!
//! Combines DeepSeek Harness's model-relative thresholds with Pi-style
//! concrete reserve/keep-recent token settings and an optional soft limit.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextPolicy {
    pub auto: bool,
    /// Upper bound for the effective window; `0` disables the soft cap.
    pub soft_limit_tokens: usize,
    pub threshold_percent: u32,
    pub headroom_tokens: usize,
    pub reserve_tokens: usize,
    pub keep_recent_tokens: usize,
}

impl Default for ContextPolicy {
    fn default() -> Self {
        Self {
            auto: true,
            soft_limit_tokens: 128_000,
            threshold_percent: 80,
            headroom_tokens: 8_192,
            reserve_tokens: 16_384,
            keep_recent_tokens: 20_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextSpec {
    pub auto: bool,
    pub context_window: usize,
    pub max_output_tokens: Option<usize>,
    pub effective_window: usize,
    pub reserve_tokens: usize,
    pub threshold_tokens: usize,
    pub retain_tokens: usize,
}

impl ContextSpec {
    /// Percentage of the provider window used by the current projection.
    pub fn percent(&self, projected_tokens: usize) -> u32 {
        if self.effective_window == 0 {
            return 0;
        }
        let percent = projected_tokens as f64 / self.effective_window as f64 * 100.;
        percent.round().clamp(0., 100.) as u32
    }

    pub fn should_compact(&self, projected_tokens: usize) -> bool {
        self.auto && projected_tokens > self.threshold_tokens
    }
}

/// Resolve one model route's token budgets.
pub fn resolve_context_spec(
    policy: ContextPolicy,
    context_window: usize,
    max_output_tokens: Option<usize>,
) -> ContextSpec {
    let window = context_window.max(1);
    let effective_window = if policy.soft_limit_tokens == 0 {
        window
    } else {
        window.min(policy.soft_limit_tokens)
    }
    .max(1);

    let output_reserve = max_output_tokens.unwrap_or(0);
    let reserve = policy
        .reserve_tokens
        .max(1)
        .max(output_reserve.saturating_add(policy.headroom_tokens));

    let percent = policy.threshold_percent.clamp(1, 100) as usize;
    let ratio_threshold = effective_window
        .saturating_mul(percent)
        .checked_div(100)
        .unwrap_or(0)
        .max(1);
    // Keep at least half of the ratio threshold available for history even on
    // small-window models whose declared output reservation is large.
    let max_reserve = effective_window.saturating_sub((ratio_threshold / 2).max(1));
    let reserve = reserve.min(max_reserve);
    let capacity_threshold = effective_window.saturating_sub(reserve).max(1);
    let threshold_tokens = ratio_threshold.min(capacity_threshold).max(1);
    let retain_tokens = if threshold_tokens <= 1 {
        0
    } else {
        policy.keep_recent_tokens.min(threshold_tokens / 2)
    };
    ContextSpec {
        auto: policy.auto,
        context_window: window,
        max_output_tokens,
        effective_window,
        reserve_tokens: reserve,
        threshold_tokens,
        retain_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_hybrid_budget_for_large_model() {
        let spec = resolve_context_spec(ContextPolicy::default(), 1_000_000, Some(32_768));
        assert_eq!(spec.effective_window, 128_000);
        assert_eq!(spec.reserve_tokens, 40_960);
        assert_eq!(spec.threshold_tokens, 87_040);
        assert_eq!(spec.retain_tokens, 20_000);
        assert!(spec.should_compact(90_000));
        assert!(!spec.should_compact(80_000));
        assert_eq!(spec.percent(64_000), 50);
    }

    #[test]
    fn small_models_keep_room_for_history() {
        let spec = resolve_context_spec(
            ContextPolicy {
                soft_limit_tokens: 0,
                ..ContextPolicy::default()
            },
            16_000,
            Some(8_192),
        );
        assert_eq!(spec.effective_window, 16_000);
        assert!(spec.reserve_tokens < 16_000);
        assert!(spec.threshold_tokens >= 1);
        assert!(spec.retain_tokens < spec.threshold_tokens);
    }

    #[test]
    fn soft_limit_zero_disables_cap() {
        let spec = resolve_context_spec(
            ContextPolicy {
                soft_limit_tokens: 0,
                ..ContextPolicy::default()
            },
            1_000_000,
            Some(32_768),
        );
        assert_eq!(spec.effective_window, 1_000_000);
        assert_eq!(spec.threshold_tokens, 800_000);
        assert_eq!(spec.retain_tokens, 20_000);
    }
}
