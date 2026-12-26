use crate::{AppError, ErrorCode};
use std::collections::BTreeMap;

/// Only controlled values can leave the process as diagnostic fields.
pub fn is_diagnostic_field(key: &str, value: &str) -> bool {
    match key {
        "code" => ErrorCode::ALL.iter().any(|code| code.as_str() == value),
        "severity" => matches!(value, "INFO" | "WARN" | "ERROR" | "FATAL"),
        "operation" => matches!(
            value,
            "canvas.open"
                | "canvas.save"
                | "canvas.save_as"
                | "canvas.repair_index"
                | "node.move"
                | "config.load"
                | "config.save"
        ),
        "stage" => matches!(
            value,
            "verify_target"
                | "encode"
                | "assets"
                | "index_update"
                | "file_replace"
                | "index_commit"
                | "index_repair"
                | "authorize"
                | "validate"
                | "commit"
        ),
        "effect" => matches!(
            value,
            "file_replaced" | "file_unchanged" | "unknown" | "none"
        ),
        "retry" => matches!(value, "verify_target" | "repair_index" | "never" | "reload"),
        "operation_id" => value.strip_prefix("op-").is_some_and(|id| {
            (4..=32).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_hexdigit())
        }),
        "attempt" => (1..=3).contains(&value.len()) && value.bytes().all(|c| c.is_ascii_digit()),
        _ => false,
    }
}

impl AppError {
    /// Native fields, context and the source chain remain available to the caller.
    pub fn diagnostic_fields(&self) -> BTreeMap<String, String> {
        let mut fields: BTreeMap<_, _> = self
            .fields
            .iter()
            .filter(|(key, value)| is_diagnostic_field(key, value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        fields.insert("code".into(), self.code.as_str().into());
        fields.insert("severity".into(), self.severity.to_string());
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_projection_checks_keys_and_values_without_mutating_error() {
        let error = AppError::new(ErrorCode::StorageIoError, "PRIVATE")
            .context("PRIVATE")
            .with_source(std::io::Error::other("PRIVATE"))
            .with_field("path", "PRIVATE")
            .with_field("code", "INVALID_FILE")
            .with_field("operation_id", "op-7f2a")
            .with_field("attempt", "1")
            .with_field("effect", "file_replaced")
            .with_field("stage", "PRIVATE");
        let fields = error.diagnostic_fields();
        assert_eq!(fields["code"], "STORAGE_IO_ERROR");
        assert_eq!(fields["operation_id"], "op-7f2a");
        assert_eq!(fields["attempt"], "1");
        assert_eq!(fields["effect"], "file_replaced");
        assert_eq!(fields.len(), 5);
        assert_eq!(error.fields["path"], "PRIVATE");
        assert!(!is_diagnostic_field("operation_id", "op-PRIVATE"));
        assert!(!is_diagnostic_field("attempt", "123456"));
    }
}
