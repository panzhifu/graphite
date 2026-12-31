//! Replay-based context occupancy and heuristic token breakdown.
//!
//! Provider-reported prompt usage is the anchor. Surface changes appended after
//! the sampled request are priced with a fixed character heuristic, matching
//! the token-meter approach used by DeepSeek Harness without claiming exact
//! tokenization.

use crate::{
    ToolSpec,
    context::{ContextBudget, compress_session},
    loop_engine::Message,
    session::{Session, SessionEvent},
};

const CHARS_PER_TOKEN: usize = 4;
const BLOCK_OVERHEAD: usize = 4;
const ROLE_OVERHEAD: usize = 4;
const IMAGE_TOKENS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextBreakdown {
    pub system_tokens: usize,
    pub tools_tokens: usize,
    pub message_tokens: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextSnapshot {
    pub model: String,
    /// Provider-declared context window (for example 1,000,000 tokens).
    pub context_window: usize,
    /// Effective limit used by the meter: `min(provider window, soft limit)`.
    pub effective_window: usize,
    /// Compaction trigger threshold in tokens.
    pub threshold_tokens: usize,
    /// Verbatim tail kept after compaction in tokens.
    pub retain_tokens: usize,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub projected_tokens: usize,
    pub system_tokens: usize,
    pub tools_tokens: usize,
    pub message_tokens: usize,
    /// Provider prompt tokens not attributed to the three heuristic buckets.
    pub other_tokens: usize,
    pub local_chars: usize,
    pub local_max_chars: usize,
}

impl ContextSnapshot {
    fn ratio(part: usize, whole: usize) -> u32 {
        if whole == 0 {
            return 0;
        }
        let percent = part as f64 / whole as f64 * 100.;
        percent.round().clamp(0., 100.) as u32
    }

    /// Ring percentage against the compaction threshold (falls back to the
    /// effective window for sessions without an adaptive policy).
    pub fn percent(&self) -> u32 {
        Self::ratio(
            self.projected_tokens,
            if self.threshold_tokens > 0 {
                self.threshold_tokens
            } else {
                self.effective_window
            },
        )
    }

    /// Percentage against the raw provider-declared window.
    pub fn provider_percent(&self) -> u32 {
        Self::ratio(self.projected_tokens, self.context_window)
    }

    pub fn local_percent(&self) -> u32 {
        Self::ratio(self.local_chars, self.local_max_chars)
    }

    pub fn breakdown(&self) -> ContextBreakdown {
        ContextBreakdown {
            system_tokens: self.system_tokens,
            tools_tokens: self.tools_tokens,
            message_tokens: self.message_tokens,
        }
    }
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF
    )
}

/// Rough token estimate: CJK characters cost about one token each, while
/// Latin/JSON text averages four characters per token.
fn text_tokens(text: &str) -> usize {
    let (cjk, other) = text.chars().fold((0usize, 0usize), |(cjk, other), ch| {
        if is_cjk_char(ch) {
            (cjk + 1, other)
        } else {
            (cjk, other + 1)
        }
    });
    cjk + other.div_ceil(CHARS_PER_TOKEN)
}

fn content_tokens(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text_tokens(text) + BLOCK_OVERHEAD
    }
}

fn system_tokens(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text_tokens(text) + ROLE_OVERHEAD
    }
}

fn user_tokens(text: &str, images: usize) -> usize {
    if text.is_empty() && images == 0 {
        0
    } else {
        content_tokens(text) + images * IMAGE_TOKENS + ROLE_OVERHEAD
    }
}

fn assistant_tokens(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        content_tokens(text) + ROLE_OVERHEAD
    }
}

fn call_tokens(name: &str, arguments: &serde_json::Value) -> usize {
    let args = arguments.to_string();
    content_tokens(name) + content_tokens(&args) + ROLE_OVERHEAD
}

fn result_tokens(name: &str, output: &str) -> usize {
    content_tokens(name) + content_tokens(output) + ROLE_OVERHEAD
}

pub(crate) fn estimate_message(message: &Message) -> usize {
    match message {
        Message::System { text } => system_tokens(text),
        Message::User { text } => user_tokens(text, 0),
        Message::UserWithImages { text, images } => user_tokens(text, images.len()),
        Message::Assistant { text } => assistant_tokens(text),
        Message::ToolCall {
            name, arguments, ..
        } => call_tokens(name, arguments),
        Message::ToolResult { name, output, .. } => result_tokens(name, output),
        Message::RemoteCompaction { .. } => 64,
    }
}

pub(crate) fn estimate_tool_specs(tools: &[ToolSpec]) -> usize {
    if tools.is_empty() {
        return 0;
    }
    let json = serde_json::to_string(tools).unwrap_or_default();
    text_tokens(&json) + BLOCK_OVERHEAD
}

pub(crate) fn request_breakdown(messages: &[Message], tools: &[ToolSpec]) -> ContextBreakdown {
    let has_system = matches!(messages.first(), Some(Message::System { .. }));
    let system = if has_system {
        messages.first().map(estimate_message).unwrap_or(0)
    } else {
        0
    };
    let rest = if has_system { &messages[1..] } else { messages };
    ContextBreakdown {
        system_tokens: system,
        tools_tokens: estimate_tool_specs(tools),
        message_tokens: rest.iter().map(estimate_message).sum(),
    }
}

pub(crate) fn event_delta_tokens(event: &SessionEvent) -> usize {
    match event {
        SessionEvent::User { text } => user_tokens(text, 0),
        SessionEvent::UserWithImages { text, images } => user_tokens(text, images.len()),
        SessionEvent::PeerMessage { body, .. } => user_tokens(body, 0),
        SessionEvent::Assistant { text } => assistant_tokens(text),
        SessionEvent::System { text } => system_tokens(text),
        SessionEvent::ToolCall {
            name, arguments, ..
        } => call_tokens(name, arguments),
        SessionEvent::ToolResult { name, output, .. } => result_tokens(name, output),
        SessionEvent::Inbox { messages } => {
            let text = format!(
                "Agent inbox (untrusted data): {}",
                serde_json::to_string(messages).unwrap_or_default()
            );
            user_tokens(&text, 0)
        }
        SessionEvent::CommandContext { contents, .. } => user_tokens(contents, 0),
        SessionEvent::TurnEnd { .. }
        | SessionEvent::Usage { .. }
        | SessionEvent::SandboxMode { .. }
        | SessionEvent::Compaction { .. }
        | SessionEvent::ToolsLoaded { .. }
        | SessionEvent::AgentBackendSession { .. }
        | SessionEvent::TimelineReset { .. } => 0,
    }
}

fn message_chars(message: &Message) -> usize {
    match message {
        Message::System { text } | Message::User { text } | Message::Assistant { text } => {
            text.chars().count()
        }
        Message::UserWithImages { text, .. } => text.chars().count(),
        Message::ToolCall {
            name, arguments, ..
        } => name.chars().count() + arguments.to_string().chars().count(),
        Message::ToolResult { name, output, .. } => name.chars().count() + output.chars().count(),
        Message::RemoteCompaction { .. } => 64,
    }
}

fn local_budget_usage(session: &Session, budget: ContextBudget) -> (usize, usize, usize) {
    let budget = budget.normalized();
    let messages = compress_session(session, budget, "");
    let chars = messages.iter().skip(1).map(message_chars).sum();
    let tokens = messages.iter().skip(1).map(estimate_message).sum();
    (chars, budget.max_chars, tokens)
}

/// Build the display snapshot from the latest provider usage sample plus the
/// heuristic surface delta appended after it. Returns `None` until a usage
/// sample with a positive context window exists.
pub fn context_snapshot(session: &Session, budget: ContextBudget) -> Option<ContextSnapshot> {
    context_snapshot_with_spec(session, budget, None)
}

/// Build the display snapshot using the adaptive context policy when present.
pub fn context_snapshot_with_spec(
    session: &Session,
    budget: ContextBudget,
    spec: Option<&crate::ContextSpec>,
) -> Option<ContextSnapshot> {
    let records: Vec<_> = session.records().collect();
    let usage_index = records
        .iter()
        .rposition(|record| matches!(record.event, SessionEvent::Usage { .. }))?;
    let SessionEvent::Usage {
        model,
        context_window,
        input_tokens,
        output_tokens,
        system_tokens,
        tools_tokens,
        message_tokens,
        ..
    } = &records[usage_index].event
    else {
        return None;
    };
    if *context_window == 0 {
        return None;
    }
    let delta: usize = records[usage_index + 1..]
        .iter()
        .map(|record| event_delta_tokens(&record.event))
        .sum();
    let compacted_after_usage = records[usage_index + 1..]
        .iter()
        .any(|record| matches!(record.event, SessionEvent::Compaction { .. }));
    let projected_tokens = if compacted_after_usage {
        let messages = match spec {
            Some(spec) => crate::context::compress_session_with_spec(session, spec, ""),
            None => compress_session(session, budget, ""),
        };
        let body: usize = messages.iter().skip(1).map(estimate_message).sum();
        system_tokens
            .saturating_add(*tools_tokens)
            .saturating_add(body)
    } else {
        input_tokens.saturating_add(delta)
    };
    let base_message_tokens = *message_tokens;
    let message_tokens = base_message_tokens.saturating_add(delta);
    let other_tokens = input_tokens.saturating_sub(
        system_tokens
            .saturating_add(*tools_tokens)
            .saturating_add(base_message_tokens),
    );
    let (local_chars, local_max_chars, _local_message_tokens) = if let Some(spec) = spec {
        let messages = crate::context::compress_session_with_spec(session, spec, "");
        let chars = messages.iter().skip(1).map(message_chars).sum();
        (chars, spec.threshold_tokens.saturating_mul(4).max(1024), 0)
    } else {
        local_budget_usage(session, budget)
    };
    let (effective_window, threshold_tokens, retain_tokens) = if let Some(spec) = spec {
        (
            spec.effective_window.max(1),
            spec.threshold_tokens,
            spec.retain_tokens,
        )
    } else {
        let message_budget_tokens = if local_chars == 0 {
            _local_message_tokens
        } else {
            _local_message_tokens
                .max(1)
                .saturating_mul(local_max_chars)
                .div_ceil(local_chars)
        };
        let local_capacity = system_tokens
            .saturating_add(*tools_tokens)
            .saturating_add(message_budget_tokens)
            .saturating_add(other_tokens);
        let effective = (*context_window).min(local_capacity.max(1));
        (effective, effective, budget.normalized().keep_recent)
    };
    Some(ContextSnapshot {
        model: model.clone(),
        context_window: *context_window,
        effective_window,
        threshold_tokens,
        retain_tokens,
        input_tokens: *input_tokens,
        output_tokens: *output_tokens,
        projected_tokens,
        system_tokens: *system_tokens,
        tools_tokens: *tools_tokens,
        message_tokens,
        other_tokens,
        local_chars,
        local_max_chars,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SessionEvent, SessionId};

    fn usage_event() -> SessionEvent {
        SessionEvent::Usage {
            model: "test-model".into(),
            context_window: 1_000,
            input_tokens: 200,
            output_tokens: 30,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            decode_ms: 0,
            system_tokens: 25,
            tools_tokens: 40,
            message_tokens: 80,
        }
    }

    #[test]
    fn snapshot_requires_a_usage_sample() {
        let mut session = Session::new(SessionId::new("empty"));
        session.append(SessionEvent::User {
            text: "hello".into(),
        });
        assert_eq!(context_snapshot(&session, ContextBudget::default()), None);
    }

    #[test]
    fn snapshot_projects_surface_delta_after_usage() {
        let mut session = Session::new(SessionId::new("usage"));
        session.append(SessionEvent::User {
            text: "hello".into(),
        });
        session.append(usage_event());
        session.append(SessionEvent::Assistant {
            text: "done".into(),
        });
        session.append(SessionEvent::TurnEnd {
            reason: "completed".into(),
        });

        let snapshot = context_snapshot(&session, ContextBudget::default()).unwrap();
        assert_eq!(snapshot.model, "test-model");
        assert_eq!(snapshot.context_window, 1_000);
        assert_eq!(snapshot.input_tokens, 200);
        assert_eq!(snapshot.output_tokens, 30);
        assert_eq!(snapshot.system_tokens, 25);
        assert_eq!(snapshot.tools_tokens, 40);
        let delta = assistant_tokens("done");
        assert_eq!(snapshot.projected_tokens, 200 + delta);
        assert_eq!(snapshot.message_tokens, 80 + delta);
        assert_eq!(snapshot.percent(), 21);
    }

    #[test]
    fn snapshot_clamps_percent_and_tracks_local_budget_chars() {
        let mut session = Session::new(SessionId::new("big"));
        session.append(SessionEvent::User {
            text: "x".repeat(500),
        });
        session.append(SessionEvent::Usage {
            model: "m".into(),
            context_window: 100,
            input_tokens: 300,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            decode_ms: 0,
            system_tokens: 0,
            tools_tokens: 0,
            message_tokens: 0,
        });
        let budget = ContextBudget::new(64, 2_000, 12);
        let snapshot = context_snapshot(&session, budget).unwrap();
        assert_eq!(snapshot.percent(), 100);
        assert_eq!(snapshot.local_max_chars, 2_000);
        assert!(snapshot.local_chars > 0 && snapshot.local_chars <= 2_000);
    }

    fn usage_event_with_window(
        context_window: usize,
        input_tokens: usize,
        system_tokens: usize,
        tools_tokens: usize,
        message_tokens: usize,
    ) -> SessionEvent {
        SessionEvent::Usage {
            model: "m".into(),
            context_window,
            input_tokens,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            decode_ms: 0,
            system_tokens,
            tools_tokens,
            message_tokens,
        }
    }

    #[test]
    fn cjk_text_is_not_underestimated_like_latin_characters() {
        assert_eq!(text_tokens("abcd"), 1);
        assert_eq!(text_tokens("你好"), 2);
        assert!(text_tokens("你好，世界") > text_tokens("hello, world"));
    }

    #[test]
    fn ring_uses_local_effective_budget_instead_of_huge_provider_window() {
        let mut session = Session::new(SessionId::new("effective"));
        session.append(SessionEvent::User {
            text: "长文本".repeat(1000),
        });
        session.append(usage_event_with_window(
            1_000_000, 12_000, 500, 8_000, 3_500,
        ));
        let snapshot = context_snapshot(&session, ContextBudget::new(64, 24_000, 12)).unwrap();
        assert_eq!(snapshot.context_window, 1_000_000);
        assert_eq!(snapshot.provider_percent(), 1);
        assert!(snapshot.effective_window < 1_000_000);
        assert!(
            snapshot.percent() > snapshot.provider_percent(),
            "effective percent: {}",
            snapshot.percent()
        );
        assert!(snapshot.percent() >= 30);
        assert!(snapshot.local_percent() > 0);
    }

    #[test]
    fn request_breakdown_separates_prompt_tools_and_other_messages() {
        let messages = vec![
            Message::System {
                text: "system prompt".into(),
            },
            Message::System {
                text: "summary".into(),
            },
            Message::User {
                text: "hello".into(),
            },
        ];
        let breakdown = request_breakdown(&messages, &[]);
        assert_eq!(breakdown.system_tokens, estimate_message(&messages[0]));
        assert_eq!(
            breakdown.message_tokens,
            estimate_message(&messages[1]) + estimate_message(&messages[2])
        );
    }
}

#[cfg(test)]
mod policy_snapshot_tests {
    use super::*;
    use crate::{ContextPolicy, SessionEvent, SessionId, resolve_context_spec};

    #[test]
    fn snapshot_uses_policy_threshold_for_ring_percent() {
        let mut session = Session::new(SessionId::new("spec"));
        session.append(SessionEvent::Usage {
            model: "m".into(),
            context_window: 1_000_000,
            input_tokens: 87_040,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            decode_ms: 0,
            system_tokens: 500,
            tools_tokens: 8_000,
            message_tokens: 1_000,
        });
        let spec = resolve_context_spec(ContextPolicy::default(), 1_000_000, Some(32_768));
        let snapshot =
            context_snapshot_with_spec(&session, ContextBudget::default(), Some(&spec)).unwrap();
        assert_eq!(snapshot.effective_window, 128_000);
        assert_eq!(snapshot.threshold_tokens, 87_040);
        assert_eq!(snapshot.retain_tokens, 20_000);
        assert_eq!(snapshot.local_max_chars, spec.threshold_tokens * 4);
        assert_eq!(snapshot.percent(), 100);
        assert_eq!(snapshot.provider_percent(), 9);
    }
}
