use pg_log::{LevelFilter, LogConfig, LogEntry};

#[test]
fn off_suppresses_all_entry_points_and_never_opens_a_file() {
    let directory = std::env::temp_dir().join(format!("graphite-off-{}", std::process::id()));
    let handle = pg_log::init(&LogConfig {
        directory: directory.clone(),
        level: LevelFilter::Off,
        ..Default::default()
    })
    .unwrap();
    pg_log::log_error(&pg_error::AppError::operation_failed("SENSITIVE"));
    log::error!(target:"pg_model","SENSITIVE");
    handle.record_structured(LogEntry {
        seq: 0,
        timestamp: "0".into(),
        level: "ERROR".into(),
        target: "pg_error".into(),
        message: "SENSITIVE".into(),
        fields: Default::default(),
    });
    pg_log::flush();
    assert_eq!(handle.current_seq(), 0);
    assert!(!handle.is_degraded());
    assert!(!directory.exists());
}
