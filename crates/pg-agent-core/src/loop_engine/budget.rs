//! Per-turn step, wall-time, and token budgets with advisory reminders.
//!
//! Interactive root turns keep no hard step cap and only receive time/token
//! safety reminders. Background turns opt into bounded budgets; reaching a hard
//! limit ends the turn with [`TurnEndReason::BudgetExhausted`] or
//! [`TurnEndReason::MaxSteps`] instead of surfacing an error.

use std::time::{Duration, Instant};

use super::types::TurnEndReason;
use crate::session::{Session, SessionEvent};

const INTERACTIVE_WARN_WALL_TIME: Duration = Duration::from_secs(10 * 60);
const INTERACTIVE_WARN_TOTAL_TOKENS: u64 = 1_000_000;
const BACKGROUND_SOFT_STEPS: usize = 50;
const BACKGROUND_HARD_STEPS: usize = 100;
const BACKGROUND_WARN_WALL_TIME: Duration = Duration::from_secs(5 * 60);
const BACKGROUND_MAX_WALL_TIME: Duration = Duration::from_secs(10 * 60);
const BACKGROUND_WARN_TOTAL_TOKENS: u64 = 800_000;
const BACKGROUND_MAX_TOTAL_TOKENS: u64 = 2_000_000;

/// Resource and step budget for one agent turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnBudget {
    /// Tool rounds after which one advisory wrap-up reminder is injected.
    pub soft_steps: Option<usize>,
    /// Tool rounds after which the turn ends with [`TurnEndReason::MaxSteps`].
    pub hard_steps: Option<usize>,
    /// Advisory wall-clock threshold; repeated once per interval while running.
    pub warn_wall_time: Option<Duration>,
    /// Wall-clock limit that ends the turn with [`TurnEndReason::BudgetExhausted`].
    pub max_wall_time: Option<Duration>,
    /// Advisory cumulative token threshold; repeated once per interval.
    pub warn_total_tokens: Option<u64>,
    /// Cumulative token limit that ends the turn with [`TurnEndReason::BudgetExhausted`].
    pub max_total_tokens: Option<u64>,
}

impl TurnBudget {
    /// Disables every budget and reminder.
    pub const fn unlimited() -> Self {
        Self {
            soft_steps: None,
            hard_steps: None,
            warn_wall_time: None,
            max_wall_time: None,
            warn_total_tokens: None,
            max_total_tokens: None,
        }
    }

    /// Interactive root default: no hard limits, only time/token safety reminders.
    pub const fn interactive() -> Self {
        Self {
            soft_steps: None,
            hard_steps: None,
            warn_wall_time: Some(INTERACTIVE_WARN_WALL_TIME),
            max_wall_time: None,
            warn_total_tokens: Some(INTERACTIVE_WARN_TOTAL_TOKENS),
            max_total_tokens: None,
        }
    }

    /// Bounded budget for unattended background/peer turns.
    pub const fn background() -> Self {
        Self {
            soft_steps: Some(BACKGROUND_SOFT_STEPS),
            hard_steps: Some(BACKGROUND_HARD_STEPS),
            warn_wall_time: Some(BACKGROUND_WARN_WALL_TIME),
            max_wall_time: Some(BACKGROUND_MAX_WALL_TIME),
            warn_total_tokens: Some(BACKGROUND_WARN_TOTAL_TOKENS),
            max_total_tokens: Some(BACKGROUND_MAX_TOTAL_TOKENS),
        }
    }
}

impl Default for TurnBudget {
    fn default() -> Self {
        Self::interactive()
    }
}

pub(super) enum ResourceCheck {
    Continue(Vec<String>),
    Stop(String),
}

pub(super) struct BudgetTracker {
    budget: TurnBudget,
    started_at: Instant,
    approval_paused: Duration,
    total_tokens: u64,
    warned_soft_steps: bool,
    next_wall_warning: Option<Duration>,
    next_token_warning: Option<u64>,
}

impl BudgetTracker {
    pub(super) fn new(budget: TurnBudget) -> Self {
        let next_wall_warning = budget.warn_wall_time.filter(|interval| !interval.is_zero());
        let next_token_warning = budget.warn_total_tokens.filter(|interval| *interval > 0);
        Self {
            budget,
            started_at: Instant::now(),
            approval_paused: Duration::ZERO,
            total_tokens: 0,
            warned_soft_steps: false,
            next_wall_warning,
            next_token_warning,
        }
    }

    pub(super) fn pause_approval(&mut self, waited: Duration) {
        self.approval_paused = self.approval_paused.saturating_add(waited);
    }

    pub(super) fn add_tokens(&mut self, tokens: u64) {
        self.total_tokens = self.total_tokens.saturating_add(tokens);
    }

    pub(super) fn elapsed(&self) -> Duration {
        self.started_at
            .elapsed()
            .saturating_sub(self.approval_paused)
    }

    pub(super) fn soft_step_warning(&mut self, step: usize) -> Option<String> {
        let limit = self.budget.soft_steps?;
        if self.warned_soft_steps || step < limit {
            return None;
        }
        self.warned_soft_steps = true;
        Some(format!(
            "回合预算提醒（系统自动注入）：本回合已执行 {step} 轮工具调用（软上限 {limit}）。请先总结当前进展、确认剩余工作并尽快收尾；如果任务尚未完成，请调整方案而不是继续重复调用。"
        ))
    }

    /// Checks hard time/token limits and returns periodic advisory warnings.
    pub(super) fn check_resources(&mut self) -> ResourceCheck {
        let elapsed = self.elapsed();
        if let Some(limit) = self.budget.max_wall_time
            && elapsed >= limit
        {
            return ResourceCheck::Stop(format!(
                "回合预算提醒（系统自动注入）：本回合执行时间达到上限（{} 秒），已停止本回合。",
                limit.as_secs()
            ));
        }
        if let Some(limit) = self.budget.max_total_tokens
            && self.total_tokens >= limit
        {
            return ResourceCheck::Stop(format!(
                "回合预算提醒（系统自动注入）：本回合累计 token 达到上限（{limit}），已停止本回合。"
            ));
        }

        let mut warnings = Vec::new();
        if let Some(interval) = self.budget.warn_wall_time
            && let Some(next) = self.next_wall_warning
            && elapsed >= next
        {
            warnings.push(format!(
                "回合预算提醒（系统自动注入）：本回合已执行约 {} 秒（提醒阈值 {} 秒），尚未结束。请检查是否陷入循环，优先收尾并给出明确进展或剩余事项。",
                elapsed.as_secs(),
                interval.as_secs()
            ));
            self.next_wall_warning = Some(elapsed.saturating_add(interval));
        }
        if let Some(interval) = self.budget.warn_total_tokens
            && let Some(next) = self.next_token_warning
            && self.total_tokens >= next
        {
            warnings.push(format!(
                "回合预算提醒（系统自动注入）：本回合累计模型 token 已使用约 {}（提醒阈值 {}）。请控制上下文与工具输出，优先完成任务或说明停滞原因。",
                self.total_tokens, interval
            ));
            self.next_token_warning = Some(self.total_tokens.saturating_add(interval));
        }
        ResourceCheck::Continue(warnings)
    }
}

/// Appends warnings or a stop message and returns the turn-ending reason.
pub(super) fn apply_resource_check(
    session: &mut Session,
    check: ResourceCheck,
) -> Option<TurnEndReason> {
    match check {
        ResourceCheck::Continue(warnings) => {
            for text in warnings {
                session.append(SessionEvent::System { text });
            }
            None
        }
        ResourceCheck::Stop(message) => {
            session.append(SessionEvent::System { text: message });
            Some(TurnEndReason::BudgetExhausted)
        }
    }
}
