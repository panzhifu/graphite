//! Advisory guards for unproductive tool-call loops within one turn:
//! consecutive repeats, alternating/periodic repeats inside a sliding window,
//! consecutive failures (even with different arguments), and repeated identical
//! successful outputs. Reminders are injected into the session; the model
//! remains in control, so a long task is never terminated by a hard
//! repeat/stall cap.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};

use serde_json::Value;

const RECENT_WINDOW: usize = 16;
const WINDOW_REPEAT_THRESHOLD: usize = 4;

pub(super) struct LoopGuards {
    pub repeat: RepeatGuard,
    pub failures: ConsecutiveFailureGuard,
    pub outputs: RepeatedOutputGuard,
}

impl LoopGuards {
    pub(super) fn new() -> Self {
        Self {
            repeat: RepeatGuard::new(),
            failures: ConsecutiveFailureGuard::new(),
            outputs: RepeatedOutputGuard::new(),
        }
    }
}

/// Reminds when one tool keeps returning the same successful output even
/// though its arguments changed (for example paginating past the end of a file
/// or re-querying unchanged state).
pub(super) struct RepeatedOutputGuard {
    last: Option<(String, u64, usize)>,
}

impl RepeatedOutputGuard {
    pub(super) fn new() -> Self {
        Self { last: None }
    }

    pub(super) fn record(&mut self, tool: &str, output: &str) -> Option<String> {
        let hash = output_fingerprint(output);
        let count = match &self.last {
            Some((previous_tool, previous_hash, count))
                if previous_tool == tool && *previous_hash == hash =>
            {
                count.saturating_add(1)
            }
            _ => 1,
        };
        self.last = Some((tool.to_owned(), hash, count));
        if !matches!(count, 3 | 5 | 8) && !(count > 8 && count % 5 == 0) {
            return None;
        }
        Some(format!(
            "工具调用提醒（系统自动注入）：工具 {tool} 连续 {count} 次返回相同结果，可能没有实际进展。请检查参数是否无效或改用其他方法，不要继续重复读取或查询。"
        ))
    }
}

fn output_fingerprint(output: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    output.hash(&mut hasher);
    hasher.finish()
}

pub(super) struct ConsecutiveFailureGuard {
    count: usize,
}

impl ConsecutiveFailureGuard {
    pub(super) fn new() -> Self {
        Self { count: 0 }
    }

    /// Record one tool result (`ok` plus whether its output carries a
    /// structured environment diagnosis) and return a reminder at the
    /// 3rd/5th/8th consecutive failure, then every 5 failures. Any success
    /// resets the streak; the loop keeps running for the model to decide.
    pub(super) fn record(&mut self, tool: &str, failed: bool) -> Option<String> {
        if !failed {
            self.count = 0;
            return None;
        }
        self.count = self.count.saturating_add(1);
        if !matches!(self.count, 3 | 5 | 8) && !(self.count > 8 && self.count % 5 == 0) {
            return None;
        }
        Some(failure_reminder(tool, self.count))
    }
}

/// A tool result may carry a top-level `diagnosis` object describing an
/// environment or policy failure even when the tool itself returned `ok`.
pub(super) fn output_reports_diagnosis(output: &str) -> bool {
    serde_json::from_str::<Value>(output)
        .ok()
        .and_then(|value| value.get("diagnosis").cloned())
        .is_some_and(|diagnosis| !diagnosis.is_null())
}

fn failure_reminder(tool: &str, count: usize) -> String {
    format!(
        "工具调用提醒（系统自动注入）：连续 {count} 次工具调用失败（含换参数/换命令的尝试，最近一次为 {tool}）。请先分析失败原因，不要继续换命令硬试；如果是沙箱、网络、权限或环境限制，直接停下向用户说明原因，或改用真正可用的工具。"
    )
}

pub(super) struct RepeatGuard {
    chain: Option<(String, usize)>,
    recent: VecDeque<String>,
    window_counts: HashMap<String, usize>,
    window_warned: HashSet<String>,
}

impl RepeatGuard {
    pub(super) fn new() -> Self {
        Self {
            chain: None,
            recent: VecDeque::with_capacity(RECENT_WINDOW),
            window_counts: HashMap::new(),
            window_warned: HashSet::new(),
        }
    }

    /// Record one tool call and return an advisory reminder at the 3rd/5th/8th
    /// consecutive identical repeat (then every 5 repeats) or when the same
    /// canonical call appears 4 times inside the recent sliding window, which
    /// catches alternating/periodic loops such as `A, B, A, B`. Arguments are
    /// canonicalized recursively so object key order cannot hide a loop; the
    /// reminder never hard-stops the turn.
    pub(super) fn record(&mut self, tool: &str, arguments: &Value) -> Option<String> {
        let canonical = canonical_json(arguments);
        let key = format!("{tool}\0{canonical}");
        let consecutive = match self.chain.as_ref() {
            Some((previous, count)) if previous == &key => count.saturating_add(1),
            _ => 1,
        };
        self.chain = Some((key.clone(), consecutive));

        if self.recent.len() >= RECENT_WINDOW
            && let Some(evicted) = self.recent.pop_front()
            && let Some(count) = self.window_counts.get_mut(&evicted)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.window_counts.remove(&evicted);
                self.window_warned.remove(&evicted);
            }
        }
        self.recent.push_back(key.clone());
        *self.window_counts.entry(key.clone()).or_insert(0) += 1;
        let window_count = self.window_counts.get(&key).copied().unwrap_or(0);

        if matches!(consecutive, 3 | 5 | 8) || (consecutive > 8 && consecutive % 5 == 0) {
            return Some(reminder(tool, consecutive, &canonical));
        }
        if consecutive == 1
            && window_count >= WINDOW_REPEAT_THRESHOLD
            && self.window_warned.insert(key)
        {
            return Some(window_reminder(tool, window_count, &canonical));
        }
        None
    }
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                out.push_str(&canonical_json(&map[key]));
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let rendered: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", rendered.join(","))
        }
        other => other.to_string(),
    }
}

fn argument_preview(arguments: &str) -> String {
    let preview: String = arguments.chars().take(500).collect();
    let omitted = arguments
        .chars()
        .count()
        .saturating_sub(preview.chars().count());
    if omitted > 0 {
        format!("{preview}… (+{omitted} more chars)")
    } else {
        preview
    }
}

fn window_reminder(tool: &str, count: usize, arguments: &str) -> String {
    format!(
        "工具调用提醒（系统自动注入）：最近 {RECENT_WINDOW} 次工具调用中，相同调用已出现 {count} 次（可能是交替或周期性重复）。\n- tool: {tool}\n- arguments: {}\n请检查是否在重复相同的操作或失败，换方案或直接结束。",
        argument_preview(arguments)
    )
}

fn reminder(tool: &str, count: usize, arguments: &str) -> String {
    if count == 3 {
        return "工具调用提醒（系统自动注入）：你正在用相同参数重复调用同一个工具。请先分析上一次返回结果，再决定换方法、换参数或直接结束，不要继续重复调用。".into();
    }
    format!(
        "工具调用提醒（系统自动注入）：检测到重复调用:\n- tool: {tool}\n- consecutive_calls: {count}\n- arguments: {}\n这些重复调用没有进展；请不要再用相同参数调用该工具，检查最新结果并换方案或结束。",
        argument_preview(arguments)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn key_order_is_canonical_and_thresholds_fire() {
        let mut guard = RepeatGuard::new();
        assert!(guard.record("shell", &json!({"b": 2, "a": 1})).is_none());
        assert!(guard.record("shell", &json!({"a": 1, "b": 2})).is_none());
        let reminder = guard.record("shell", &json!({"b": 2, "a": 1})).unwrap();
        assert!(reminder.contains("相同参数"));
        assert!(guard.record("shell", &json!({"b": 2, "a": 1})).is_none());
        let later = guard.record("shell", &json!({"b": 2, "a": 1})).unwrap();
        assert!(later.contains("consecutive_calls: 5"));
        assert!(guard.record("other", &json!({})).is_none());
    }

    #[test]
    fn consecutive_failures_remind_even_with_changing_arguments() {
        let mut guard = ConsecutiveFailureGuard::new();
        assert!(guard.record("developer.shell", true).is_none());
        assert!(guard.record("developer.shell", true).is_none());
        let reminder = guard.record("developer.shell", true).unwrap();
        assert!(reminder.contains("连续 3 次"));
        assert!(guard.record("developer.shell", false).is_none());
        assert!(guard.record("company.github.query", true).is_none());
        assert!(guard.record("company.github.query", true).is_none());
        assert!(
            guard
                .record("company.github.query", true)
                .unwrap()
                .contains("连续 3 次")
        );
    }

    #[test]
    fn alternating_calls_trigger_window_reminder() {
        let mut guard = RepeatGuard::new();
        let a = json!({"path": "a"});
        let b = json!({"path": "b"});
        let mut reminders = Vec::new();
        for index in 0..7 {
            let args = if index % 2 == 0 { &a } else { &b };
            if let Some(reminder) = guard.record("read", args) {
                reminders.push(reminder);
            }
        }
        assert_eq!(reminders.len(), 1);
        assert!(reminders[0].contains("交替或周期性重复"));
        // Once the signature leaves the window it can warn again.
        for index in 0..RECENT_WINDOW {
            assert!(guard.record("other", &json!({"index": index})).is_none());
        }
        let mut repeated = 0;
        for index in 0..7 {
            let args = if index % 2 == 0 { &a } else { &b };
            if guard.record("read", args).is_some() {
                repeated += 1;
            }
        }
        assert_eq!(repeated, 1);
    }

    #[test]
    fn repeated_successful_output_reminds_at_thresholds() {
        let mut guard = RepeatedOutputGuard::new();
        assert!(guard.record("read", "same").is_none());
        assert!(guard.record("read", "same").is_none());
        let reminder = guard.record("read", "same").unwrap();
        assert!(reminder.contains("连续 3 次返回相同结果"));
        assert!(guard.record("read", "different").is_none());
        assert!(guard.record("read", "different").is_none());
        assert!(guard.record("read", "different").is_some());
    }

    #[test]
    fn detects_structured_diagnosis_in_tool_output() {
        assert!(output_reports_diagnosis(
            r#"{"exit_code":128,"diagnosis":{"kind":"network","hint":"x"}}"#
        ));
        assert!(!output_reports_diagnosis(
            r#"{"exit_code":1,"output":"nope"}"#
        ));
        assert!(!output_reports_diagnosis("plain text"));
    }
}
