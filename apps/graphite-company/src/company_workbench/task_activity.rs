//! Live task activity feed used by task board cards.
//!
//! Activities are persisted in the company SQLite database
//! (`company_task_activity`) so they survive restarts and are visible across
//! processes (for example the `company-mcp` child process). The in-process hub
//! keeps a hot cache / fallback when the database is unavailable.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use super::model::TaskStatus;
use super::task::Task;

pub const RECENT_LIMIT: usize = 200;
const PREVIEW_CHARS: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskActivityStatus {
    Running,
    Completed,
    Error,
}

impl TaskActivityStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Error => "error",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskActivity {
    pub sequence: u64,
    pub task_id: String,
    pub status: TaskActivityStatus,
    pub kind: String,
    pub preview: String,
    pub at: u64,
}

#[derive(Default)]
struct ActivityHub {
    sequence: u64,
    latest: HashMap<String, TaskActivity>,
    recent: VecDeque<TaskActivity>,
}

impl ActivityHub {
    fn next_sequence(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn store_activity(&mut self, activity: TaskActivity) {
        if activity.sequence > self.sequence {
            self.sequence = activity.sequence;
        }
        self.latest
            .insert(activity.task_id.clone(), activity.clone());
        if self.recent.len() >= RECENT_LIMIT {
            self.recent.pop_front();
        }
        self.recent.push_back(activity);
    }

    fn record(
        &mut self,
        task_id: &str,
        status: TaskActivityStatus,
        kind: &str,
        preview: &str,
        at: u64,
    ) -> Option<TaskActivity> {
        let task_id = task_id.trim();
        if task_id.is_empty() {
            return None;
        }
        let sequence = self.next_sequence();
        let activity = TaskActivity {
            sequence,
            task_id: task_id.to_owned(),
            status,
            kind: kind.to_owned(),
            preview: compact_preview(preview),
            at,
        };
        self.store_activity(activity.clone());
        Some(activity)
    }

    fn latest_snapshot(&self) -> HashMap<String, TaskActivity> {
        self.latest.clone()
    }

    fn latest_for(&self, task_id: &str) -> Option<TaskActivity> {
        self.latest.get(task_id.trim()).cloned()
    }

    fn recent(&self, limit: usize) -> Vec<TaskActivity> {
        let skip = self.recent.len().saturating_sub(limit);
        self.recent.iter().skip(skip).cloned().collect()
    }
}

static HUB: OnceLock<Mutex<ActivityHub>> = OnceLock::new();

fn hub() -> &'static Mutex<ActivityHub> {
    HUB.get_or_init(|| Mutex::new(ActivityHub::default()))
}

pub fn record(
    task_id: &str,
    status: TaskActivityStatus,
    kind: &str,
    preview: impl AsRef<str>,
) -> Option<TaskActivity> {
    let task_id = task_id.trim();
    if task_id.is_empty() {
        return None;
    }
    let preview = compact_preview(preview.as_ref());
    let at = now_millis();
    let persisted = persist_activity(task_id, status, kind, &preview, at);
    let mut guard = hub().lock().unwrap_or_else(|error| error.into_inner());
    let sequence = match persisted {
        Some(sequence) => sequence,
        None => guard.next_sequence(),
    };
    let activity = TaskActivity {
        sequence,
        task_id: task_id.to_owned(),
        status,
        kind: kind.to_owned(),
        preview,
        at,
    };
    guard.store_activity(activity.clone());
    drop(guard);
    super::task_activity_notify::notify();
    Some(activity)
}

fn persist_activity(
    task_id: &str,
    status: TaskActivityStatus,
    kind: &str,
    preview: &str,
    at: u64,
) -> Option<u64> {
    #[cfg(test)]
    {
        let _ = (task_id, status, kind, preview, at);
        None
    }
    #[cfg(not(test))]
    {
        let db_path = crate::company_workbench::task_activity_store::default_db_path();
        if db_path.exists() {
            crate::company_workbench::task_activity_store::insert(
                &db_path, task_id, status, kind, preview, at,
            )
            .ok()
        } else {
            None
        }
    }
}

pub fn latest_snapshot() -> HashMap<String, TaskActivity> {
    #[cfg(not(test))]
    {
        let db_path = crate::company_workbench::task_activity_store::default_db_path();
        if db_path.exists()
            && let Ok(mut snapshot) =
                crate::company_workbench::task_activity_store::latest_snapshot(&db_path)
        {
            let hub_snapshot = hub()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .latest_snapshot();
            for (task_id, activity) in hub_snapshot {
                let replace = match snapshot.get(&task_id) {
                    None => true,
                    Some(existing) => {
                        activity.at > existing.at
                            || (activity.at == existing.at && activity.sequence > existing.sequence)
                    }
                };
                if replace {
                    snapshot.insert(task_id, activity);
                }
            }
            return snapshot;
        }
    }
    let guard = hub().lock().unwrap_or_else(|error| error.into_inner());
    guard.latest_snapshot()
}

pub fn latest_for(task_id: &str) -> Option<TaskActivity> {
    let task_id = task_id.trim();
    if task_id.is_empty() {
        return None;
    }
    latest_snapshot().get(task_id).cloned()
}

pub fn recent(limit: usize) -> Vec<TaskActivity> {
    #[cfg(not(test))]
    {
        let db_path = crate::company_workbench::task_activity_store::default_db_path();
        if db_path.exists()
            && let Ok(activities) =
                crate::company_workbench::task_activity_store::recent(&db_path, limit)
            && !activities.is_empty()
        {
            return activities;
        }
    }
    let guard = hub().lock().unwrap_or_else(|error| error.into_inner());
    guard.recent(limit)
}

/// Clear the in-process cache (database rows are left untouched).
pub fn clear() {
    let mut guard = hub().lock().unwrap_or_else(|error| error.into_inner());
    *guard = ActivityHub::default();
}

#[cfg(feature = "agent")]
pub fn record_stream_event(task_id: Option<&str>, event: &pg_agent_core::AgentStreamEvent) {
    let Some(task_id) = task_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return;
    };
    match event {
        pg_agent_core::AgentStreamEvent::ToolCall { name, .. } => {
            record(
                task_id,
                TaskActivityStatus::Running,
                "tool",
                format!("调用 {name}"),
            );
        }
        pg_agent_core::AgentStreamEvent::ToolResult { name, ok, .. } => {
            record(
                task_id,
                if *ok {
                    TaskActivityStatus::Completed
                } else {
                    TaskActivityStatus::Error
                },
                "tool",
                format!("{name} {}", if *ok { "完成" } else { "失败" }),
            );
        }
        pg_agent_core::AgentStreamEvent::ToolProgress { name, progress } => {
            record(
                task_id,
                TaskActivityStatus::Running,
                "tool",
                format!("{name} · {}", progress.render_text()),
            );
        }
        _ => {}
    }
}

pub fn record_task_transition(before: TaskStatus, after: &Task) {
    let (status, preview) = transition_activity(before, after);
    record(&after.id().to_string(), status, "transition", preview);
}

fn transition_activity(before: TaskStatus, after: &Task) -> (TaskActivityStatus, String) {
    let status = match after.status() {
        TaskStatus::Blocked | TaskStatus::Cancelled => TaskActivityStatus::Error,
        TaskStatus::InProgress => TaskActivityStatus::Running,
        _ => TaskActivityStatus::Completed,
    };
    let preview = if before == after.status() {
        format!("{} · {}", status_label(after.status()), after.title())
    } else {
        format!(
            "{} → {}",
            status_label(before),
            status_label(after.status())
        )
    };
    (status, preview)
}

fn status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Proposed => "已提出",
        TaskStatus::Ready => "待开始",
        TaskStatus::InProgress => "进行中",
        TaskStatus::AwaitingDocumentReview => "待审阅",
        TaskStatus::Completed => "已完成",
        TaskStatus::Blocked => "阻塞",
        TaskStatus::Cancelled => "已取消",
    }
}

pub(super) fn compact_preview(text: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= PREVIEW_CHARS {
        return compact;
    }
    let mut preview: String = compact.chars().take(PREVIEW_CHARS).collect();
    preview.push('…');
    preview
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_keeps_latest_per_task_and_recent_order() {
        let mut hub = ActivityHub::default();
        let first = hub
            .record("task-a", TaskActivityStatus::Running, "tool", "调用 x", 10)
            .unwrap();
        let second = hub
            .record(
                "task-b",
                TaskActivityStatus::Completed,
                "message",
                "已处理",
                20,
            )
            .unwrap();
        let third = hub
            .record("task-a", TaskActivityStatus::Error, "tool", "失败", 30)
            .unwrap();
        assert_eq!(first.sequence, 1);
        assert_eq!(second.sequence, 2);
        assert_eq!(third.sequence, 3);
        assert_eq!(hub.latest_for("task-a").unwrap().preview, "失败");
        assert_eq!(
            hub.latest_for("task-a").unwrap().status,
            TaskActivityStatus::Error
        );
        assert_eq!(hub.latest_for("task-b").unwrap().preview, "已处理");
        let recent = hub.recent(2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].sequence, 2);
        assert_eq!(recent[1].sequence, 3);
        assert_eq!(hub.latest_snapshot().len(), 2);
    }

    #[test]
    fn hub_ignores_empty_task_id_and_truncates_preview() {
        let mut hub = ActivityHub::default();
        assert!(
            hub.record("  ", TaskActivityStatus::Running, "tool", "x", 1)
                .is_none()
        );
        let long = "字".repeat(PREVIEW_CHARS + 20);
        let activity = hub
            .record("task-c", TaskActivityStatus::Running, "tool", &long, 1)
            .unwrap();
        assert_eq!(activity.preview.chars().count(), PREVIEW_CHARS + 1);
        assert!(activity.preview.ends_with('…'));
    }

    #[cfg(feature = "agent")]
    #[test]
    fn stream_tool_events_record_task_activity() {
        let task_id = "test-stream-activity-task";
        record_stream_event(
            Some(task_id),
            &pg_agent_core::AgentStreamEvent::ToolCall {
                name: "company.task.update".into(),
                arguments: serde_json::json!({"task_id": task_id, "action": "start"}),
            },
        );
        let running = latest_for(task_id).unwrap();
        assert_eq!(running.status, TaskActivityStatus::Running);
        assert!(running.preview.contains("company.task.update"));
        record_stream_event(
            Some(task_id),
            &pg_agent_core::AgentStreamEvent::ToolResult {
                name: "company.task.update".into(),
                ok: true,
                output: String::new(),
            },
        );
        let completed = latest_for(task_id).unwrap();
        assert_eq!(completed.status, TaskActivityStatus::Completed);
        assert!(completed.preview.ends_with("完成"));
        record_stream_event(
            None,
            &pg_agent_core::AgentStreamEvent::ToolCall {
                name: "company.task.query".into(),
                arguments: serde_json::json!({}),
            },
        );
        assert_eq!(
            latest_for(task_id).unwrap().status,
            TaskActivityStatus::Completed
        );
    }

    #[test]
    fn transition_activity_maps_status_and_labels() {
        let mut task = Task::new("转换活动", None, None, Vec::new())
            .unwrap()
            .with_project(Some("PRJ-0001".into()));
        task.mark_ready().unwrap();
        let (status, preview) = transition_activity(TaskStatus::Proposed, &task);
        assert_eq!(status, TaskActivityStatus::Completed);
        assert_eq!(preview, "已提出 → 待开始");
        task.block("等待依赖").unwrap();
        let (status, preview) = transition_activity(TaskStatus::Ready, &task);
        assert_eq!(status, TaskActivityStatus::Error);
        assert_eq!(preview, "待开始 → 阻塞");
    }
}
