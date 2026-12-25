use pg_error::{AppError, ErrorCode};
use pg_log::{LogConfig, LogEntry};
use std::{collections::BTreeMap, fs};

#[test]
fn all_log_entries_are_filtered_before_fanout_and_rotation_failure_is_isolated() {
    let directory =
        std::env::temp_dir().join(format!("graphite-structured-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let config = LogConfig {
        directory: directory.clone(),
        max_bytes: 1024,
        ..Default::default()
    };
    let handle = pg_log::init(&config).unwrap();
    assert!(!handle.is_degraded());
    let error = AppError::new(ErrorCode::StorageIoError, "SENSITIVE message")
        .with_field("path", "SENSITIVE path")
        .with_field("token", "SENSITIVE token")
        .with_field("stage", "index_commit")
        .with_field("effect", "file_replaced")
        .with_field("retry", "repair_index")
        .with_field("operation", "canvas.save")
        .context("SENSITIVE context")
        .with_source(std::io::Error::other("SENSITIVE source"));
    pg_log::log_error(&error);
    assert!(error.chain().join(" ").contains("SENSITIVE"));
    log::info!(target:"pg_model::SENSITIVE","SENSITIVE ordinary");
    handle.record_structured(LogEntry {
        seq: 99,
        timestamp: "SENSITIVE".into(),
        level: "ERROR".into(),
        target: "pg_SENSITIVE".into(),
        message: "SENSITIVE structured".into(),
        fields: BTreeMap::from([
            ("operation".into(), "SENSITIVE".into()),
            ("chain".into(), "SENSITIVE".into()),
            ("code".into(), "SENSITIVE".into()),
        ]),
    });
    assert!(std::panic::catch_unwind(|| panic!("SENSITIVE panic")).is_err());
    pg_log::flush();
    let entries = handle.entries_since(0, None, None);
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].fields["effect"], "file_replaced");
    assert_eq!(entries[0].fields["stage"], "index_commit");
    assert_eq!(entries[0].fields["code"], "STORAGE_IO_ERROR");
    assert_eq!(entries[0].fields.len(), 6);
    assert_eq!(entries[3].message, "application panic");
    assert!(
        entries
            .iter()
            .all(|entry| !entry.to_json_line().contains("SENSITIVE"))
    );
    let lines = fs::read_to_string(directory.join("graphite.log")).unwrap();
    assert!(!lines.contains("SENSITIVE"));
    assert_eq!(lines.lines().count(), 4);
    fs::create_dir(directory.join("graphite.1.log")).unwrap();
    for _ in 0..10 {
        log::info!(target:"pg_storage", "SENSITIVE");
    }
    pg_log::flush();
    assert!(handle.is_degraded());
    assert!(directory.join("graphite.1.log").is_dir());
    assert_eq!(
        handle
            .entries_since(0, None, Some("pg_log"))
            .iter()
            .filter(|e| e.message == "file logging unavailable")
            .count(),
        1
    );
    assert_eq!(handle.entries_since(4, None, Some("pg_storage")).len(), 10);
    fs::remove_dir_all(directory).unwrap();
}
