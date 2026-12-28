//! Advisory guard for identical consecutive tool calls within one turn.

use serde_json::Value;

pub(super) struct RepeatGuard {
    chain: Option<(String, usize)>,
}

impl RepeatGuard {
    pub(super) fn new() -> Self {
        Self { chain: None }
    }

    /// Record one tool call and return a reminder at the 3rd/5th/8th
    /// consecutive identical repeat. Arguments are canonicalized recursively so
    /// object key order cannot hide a loop.
    pub(super) fn record(&mut self, tool: &str, arguments: &Value) -> Option<String> {
        let canonical = canonical_json(arguments);
        let key = format!("{tool}\0{canonical}");
        let count = match self.chain.as_ref() {
            Some((previous, count)) if previous == &key => count.saturating_add(1),
            _ => 1,
        };
        self.chain = Some((key, count));
        if !matches!(count, 3 | 5 | 8) {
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
}
