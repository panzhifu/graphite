//! Session-wide activity, token-usage and speed readings for the composer dock.
//!
//! Mirrors DeepSeek Harness's session statistics: turn/step counts, total
//! prompt-plus-output tokens, cached prompt share and decode throughput.

use pg_agent_core::{Session, SessionEvent};

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ChatStats {
    pub(super) turns: usize,
    pub(super) steps: usize,
    pub(super) input_tokens: usize,
    pub(super) output_tokens: usize,
    pub(super) cache_read_tokens: usize,
    pub(super) decode_ms: u64,
}

impl ChatStats {
    pub(super) fn from_session(session: &Session) -> Self {
        let mut stats = Self::default();
        for event in session.events() {
            match event {
                SessionEvent::User { .. }
                | SessionEvent::UserWithImages { .. }
                | SessionEvent::PeerMessage { .. } => {
                    stats.turns += 1;
                }
                SessionEvent::Usage {
                    input_tokens,
                    output_tokens,
                    cache_read_tokens,
                    decode_ms,
                    ..
                } => {
                    stats.steps += 1;
                    stats.input_tokens = stats.input_tokens.saturating_add(*input_tokens);
                    stats.output_tokens = stats.output_tokens.saturating_add(*output_tokens);
                    stats.cache_read_tokens =
                        stats.cache_read_tokens.saturating_add(*cache_read_tokens);
                    stats.decode_ms = stats.decode_ms.saturating_add(*decode_ms);
                }
                _ => {}
            }
        }
        stats
    }

    pub(super) fn total_tokens(&self) -> usize {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    pub(super) fn cache_hit_percent(&self) -> Option<u32> {
        if self.input_tokens == 0 || self.cache_read_tokens == 0 {
            return None;
        }
        let percent = self.cache_read_tokens as f64 / self.input_tokens as f64 * 100.;
        Some(percent.round().clamp(0., 100.) as u32)
    }

    pub(super) fn tokens_per_second(&self) -> Option<f64> {
        if self.decode_ms == 0 || self.output_tokens == 0 {
            return None;
        }
        Some(self.output_tokens as f64 / (self.decode_ms as f64 / 1_000.))
    }
}

pub(super) fn scaled(value: f64) -> String {
    if value >= 100. {
        format!("{value:.0}")
    } else {
        let rounded = (value * 10.).round() / 10.;
        if (rounded - rounded.trunc()).abs() < 0.05 {
            format!("{rounded:.0}")
        } else {
            format!("{rounded:.1}")
        }
    }
}

pub(super) fn format_tokens(value: usize) -> String {
    if value < 1_000 {
        value.to_string()
    } else if value < 1_000_000 {
        format!("{}K", scaled(value as f64 / 1_000.))
    } else {
        format!("{}M", scaled(value as f64 / 1_000_000.))
    }
}

pub(super) fn format_speed(value: f64) -> String {
    if value >= 100. {
        format!("{value:.0} tok/s")
    } else {
        format!("{} tok/s", scaled(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_core::SessionId;

    #[test]
    fn formats_compact_token_counts() {
        assert_eq!(format_tokens(950), "950");
        assert_eq!(format_tokens(32_000), "32K");
        assert_eq!(format_tokens(18_200), "18.2K");
        assert_eq!(format_tokens(1_200_000), "1.2M");
        assert_eq!(format_speed(188.4), "188 tok/s");
        assert_eq!(format_speed(42.5), "42.5 tok/s");
    }

    #[test]
    fn aggregates_turns_steps_tokens_cache_and_speed() {
        let mut session = Session::new(SessionId::new("stats"));
        session.append(SessionEvent::User { text: "one".into() });
        session.append(SessionEvent::Usage {
            model: "m".into(),
            context_window: 128_000,
            input_tokens: 1_000,
            output_tokens: 50,
            cache_read_tokens: 800,
            cache_write_tokens: 0,
            decode_ms: 250,
            system_tokens: 100,
            tools_tokens: 100,
            message_tokens: 800,
        });
        session.append(SessionEvent::User { text: "two".into() });
        session.append(SessionEvent::Usage {
            model: "m".into(),
            context_window: 128_000,
            input_tokens: 2_000,
            output_tokens: 150,
            cache_read_tokens: 1_900,
            cache_write_tokens: 0,
            decode_ms: 750,
            system_tokens: 100,
            tools_tokens: 100,
            message_tokens: 1_800,
        });
        let stats = ChatStats::from_session(&session);
        assert_eq!(stats.turns, 2);
        assert_eq!(stats.steps, 2);
        assert_eq!(stats.input_tokens, 3_000);
        assert_eq!(stats.output_tokens, 200);
        assert_eq!(stats.total_tokens(), 3_200);
        assert_eq!(stats.cache_hit_percent(), Some(90));
        assert_eq!(stats.tokens_per_second(), Some(200.0));
    }

    #[test]
    fn missing_usage_or_cache_has_no_readings() {
        let session = Session::new(SessionId::new("empty"));
        let stats = ChatStats::from_session(&session);
        assert_eq!(stats.cache_hit_percent(), None);
        assert_eq!(stats.tokens_per_second(), None);
        assert_eq!(stats.total_tokens(), 0);
    }
}
