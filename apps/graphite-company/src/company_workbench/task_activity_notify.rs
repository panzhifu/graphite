//! Event-driven wakeups for task activity updates.
//!
//! In-process writes notify subscribers directly. `company-mcp` child processes
//! write activity to SQLite and send a loopback UDP ping to the parent endpoint
//! so the UI refreshes immediately instead of polling the database.

use notify::Watcher as _;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
#[cfg(not(test))]
use std::time::Duration;

use async_channel::{Sender, TrySendError};

static SUBSCRIBERS: OnceLock<Mutex<Vec<Sender<()>>>> = OnceLock::new();
static ENDPOINT: OnceLock<Option<String>> = OnceLock::new();
static DB_WATCHER: OnceLock<()> = OnceLock::new();

fn subscribers() -> &'static Mutex<Vec<Sender<()>>> {
    SUBSCRIBERS.get_or_init(|| Mutex::new(Vec::new()))
}

pub(crate) fn subscribe() -> async_channel::Receiver<()> {
    ensure_db_watcher();
    let (sender, receiver) = async_channel::bounded(1);
    subscribers()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push(sender);
    receiver
}

pub(crate) fn notify() {
    let mut list = subscribers()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    list.retain(|sender| match sender.try_send(()) {
        Ok(()) | Err(TrySendError::Full(_)) => true,
        Err(TrySendError::Closed(_)) => false,
    });
}

/// Return the loopback UDP endpoint for this process, starting the listener on first use.
pub(crate) fn endpoint() -> Option<String> {
    ensure_db_watcher();
    ENDPOINT.get_or_init(start_listener).clone()
}

fn start_listener() -> Option<String> {
    let socket = UdpSocket::bind("127.0.0.1:0").ok()?;
    let address = socket.local_addr().ok()?;
    std::thread::Builder::new()
        .name("task-activity-notify".into())
        .spawn(move || {
            let mut buffer = [0u8; 128];
            while socket.recv_from(&mut buffer).is_ok() {
                notify();
            }
        })
        .ok()?;
    Some(address.to_string())
}

fn ensure_db_watcher() {
    #[cfg(not(test))]
    {
        DB_WATCHER.get_or_init(|| {
            let _ = std::thread::Builder::new()
                .name("task-activity-db-watch".into())
                .spawn(|| {
                    let path = super::task_activity_store::default_db_path();
                    let parent = path
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| PathBuf::from("."));
                    while !parent.is_dir() {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    match watch_activity_dir(&parent) {
                        Ok(_watcher) => loop {
                            std::thread::park();
                        },
                        Err(error) => {
                            log::warn!(
                                target: "company.task_activity",
                                "filesystem watcher failed: {error}; falling back to metadata scan"
                            );
                            let mut last = db_signature(&path);
                            loop {
                                std::thread::sleep(Duration::from_millis(1000));
                                let current = db_signature(&path);
                                if current != last {
                                    last = current;
                                    notify();
                                }
                            }
                        }
                    }
                });
        });
    }
    #[cfg(test)]
    {
        let _ = &DB_WATCHER;
    }
}

fn watch_activity_dir(parent: &Path) -> notify::Result<notify::RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(|event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && is_activity_db_event(&event)
        {
            notify();
        }
    })?;
    watcher.watch(parent, notify::RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

fn is_activity_db_event(event: &notify::Event) -> bool {
    matches!(
        event.kind,
        notify::EventKind::Modify(_) | notify::EventKind::Create(_) | notify::EventKind::Remove(_)
    ) && event.paths.iter().any(|path| is_activity_db_file(path))
}

fn is_activity_db_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "agent_company.db" || name.starts_with("agent_company.db-"))
}

fn db_signature(path: &Path) -> [(Option<u64>, Option<u128>); 4] {
    let mut signature = [(None, None); 4];
    let candidates = [
        path.to_path_buf(),
        PathBuf::from(format!("{}-journal", path.display())),
        PathBuf::from(format!("{}-wal", path.display())),
        PathBuf::from(format!("{}-shm", path.display())),
    ];
    for (index, candidate) in candidates.iter().enumerate() {
        if let Ok(metadata) = std::fs::metadata(candidate) {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos());
            signature[index] = (Some(metadata.len()), modified);
        }
    }
    signature
}

/// Send a loopback wakeup ping to the parent process endpoint.
pub(crate) fn send_ping(endpoint: &str) -> bool {
    let Ok(socket) = UdpSocket::bind("127.0.0.1:0") else {
        return false;
    };
    socket.send_to(b"task-activity", endpoint).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn notify_wakes_subscribers_and_udp_ping_reaches_listener() {
        let receiver = subscribe();
        notify();
        assert!(receiver.try_recv().is_ok());

        let endpoint = endpoint().expect("loopback endpoint");
        assert!(endpoint.starts_with("127.0.0.1:"));
        let deadline = Instant::now() + Duration::from_secs(2);
        if !send_ping(&endpoint) {
            panic!("udp ping failed");
        }
        let mut received = false;
        while Instant::now() < deadline {
            if receiver.try_recv().is_ok() {
                received = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(received, "subscriber should wake on udp ping");
    }

    #[test]
    fn db_signature_changes_after_external_file_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent_company.db");
        let before = db_signature(&path);
        std::fs::write(&path, b"x").unwrap();
        let after = db_signature(&path);
        assert_ne!(before, after);
        std::fs::write(&path, b"xy").unwrap();
        assert_ne!(after, db_signature(&path));
    }

    #[test]
    fn activity_db_file_names_are_filtered() {
        assert!(is_activity_db_file(Path::new("/x/agent_company.db")));
        assert!(is_activity_db_file(Path::new(
            "/x/agent_company.db-journal"
        )));
        assert!(is_activity_db_file(Path::new("/x/agent_company.db-wal")));
        assert!(!is_activity_db_file(Path::new("/x/agent_company.db.bak")));
        assert!(!is_activity_db_file(Path::new("/x/other.db")));
    }

    #[test]
    fn filesystem_watcher_wakes_on_activity_db_file_change() {
        let dir = tempfile::tempdir().unwrap();
        let receiver = subscribe();
        let _watcher = watch_activity_dir(dir.path()).expect("watch dir");
        std::fs::write(dir.path().join("agent_company.db"), b"x").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut received = false;
        while Instant::now() < deadline {
            if receiver.try_recv().is_ok() {
                received = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(received, "filesystem watcher should notify on db write");
    }
}
