use pg_log::LogConfig;
use std::fs;

#[test]
fn failed_file_open_keeps_memory_and_stderr_available() {
    let directory =
        std::env::temp_dir().join(format!("graphite-unavailable-{}", std::process::id()));
    fs::File::create_new(&directory).unwrap();
    let handle = pg_log::init(&LogConfig {
        directory: directory.clone(),
        ..Default::default()
    })
    .unwrap();
    assert!(handle.is_degraded());
    pg_log::log_error(&pg_error::AppError::operation_failed("SENSITIVE"));
    log::warn!(target:"graphite","SENSITIVE");
    pg_log::flush();
    assert_eq!(handle.errors().len(), 1);
    assert_eq!(handle.current_seq(), 3);
    assert_eq!(fs::metadata(&directory).unwrap().len(), 0);
    fs::remove_file(&directory).unwrap();
}
