use std::sync::atomic::{AtomicU64, Ordering};

struct Existing(AtomicU64);
static EXISTING: Existing = Existing(AtomicU64::new(0));

impl log::Log for Existing {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, _: &log::Record<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn flush(&self) {}
}

#[test]
fn occupied_global_logger_keeps_owner_and_structured_memory_fallback() {
    log::set_logger(&EXISTING).unwrap();
    log::set_max_level(log::LevelFilter::Debug);
    let directory = std::env::temp_dir().join(format!("graphite-global-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let handle = pg_log::init(&pg_log::LogConfig {
        directory: directory.clone(),
        ..Default::default()
    })
    .unwrap();
    assert!(handle.is_degraded());
    pg_log::log_error(&pg_error::AppError::operation_failed("SENSITIVE"));
    assert_eq!(handle.errors().len(), 1);
    assert_eq!(EXISTING.0.load(Ordering::Relaxed), 0);
    log::debug!("existing global logger");
    assert_eq!(EXISTING.0.load(Ordering::Relaxed), 1);
    std::fs::remove_dir_all(directory).unwrap();
}
