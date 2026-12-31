//! Advisory guards for unproductive tool-call loops within one turn:
//! identical consecutive calls and consecutive failures (even with different
//! arguments). Reminders are injected into the session; the model remains in
//! control, so a long task is never terminated by a hard repeat/stall cap.

use serde_json::Value;

pub(super) struct LoopGuards {
    pub repeat: RepeatGuard,
    pub failures: ConsecutiveFailureGuard,
}

impl LoopGuards {
    pub(super) fn new() -> Self {
        Self {
            repeat: RepeatGuard::new(),
            failures: ConsecutiveFailureGuard::new(),
        }
    }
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
}

impl RepeatGuard {
    pub(super) fn new() -> Self {
        Self { chain: None }
    }

    /// Record one tool call and return a reminder at the 3rd/5th/8th
    /// consecutive identical repeat, then every 5 repeats. Arguments are
    /// canonicalized recursively so object key order cannot hide a loop; the
    /// reminder is advisory and never hard-stops the turn.
    pub(super) fn record(&mut self, tool: &str, arguments: &Value) -> Option<String> {
        let canonical = canonical_json(arguments);
        let key = format!("{tool}\0{canonical}");
        let count = match self.chain.as_ref() {
            Some((previous, count)) if previous == &key => count.saturating_add(1),
            _ => 1,
        };
        self.chain = Some((key, count));
        if !matches!(count, 3 | 5 | 8) && !(count > 8 && count % 5 == 0) {
            return None;
        }
        Some(reminder(tool, count, &canonical))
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

fn reminder(tool: &str, count: usize, arguments: &str) -> String {
    if count == 3 {
        return "工具调用提醒（系统自动注入）：你正在用相同参数重复调用同一个工具。请先分析上一次返回结果，再决定换方法、换参数或直接结束，不要继续重复调用。".into();
    }
    let preview: String = arguments.chars().take(500).collect();
    let omitted = arguments
        .chars()
        .count()
        .saturating_sub(preview.chars().count());
    let suffix = if omitted > 0 {
        format!("… (+{omitted} more chars)")
    } else {
        String::new()
    };
    format!(
        "工具调用提醒（系统自动注入）：检测到重复调用:\n- tool: {tool}\n- consecutive_calls: {count}\n- arguments: {preview}{suffix}\n这些重复调用没有进展；请不要再用相同参数调用该工具，检查最新结果并换方案或结束。"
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
