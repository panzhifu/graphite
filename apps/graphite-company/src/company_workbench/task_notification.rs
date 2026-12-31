//! Task status transition notifications delivered through the installed host sink.

use std::sync::{Arc, Mutex, OnceLock};

use pg_notify::{Notification, NotificationLevel, NotificationSink};

use super::model::TaskStatus;
use super::task::Task;

static SINK: OnceLock<Mutex<Option<Arc<dyn NotificationSink>>>> = OnceLock::new();

const PREVIEW_CHARS: usize = 120;

/// Install the host notification sink used by production task transitions.
/// Unit tests leave it uninstalled so ledger tests stay headless.
pub fn install_sink(sink: Arc<dyn NotificationSink>) {
    let slot = SINK.get_or_init(|| Mutex::new(None));
    *slot.lock().unwrap_or_else(|error| error.into_inner()) = Some(sink);
}

pub trait TaskTransitionObserver: Send + Sync {
    fn task_transition(&self, before: TaskStatus, after: &Task);
}

pub struct TaskNotificationObserver;

impl TaskTransitionObserver for TaskNotificationObserver {
    fn task_transition(&self, before: TaskStatus, after: &Task) {
        super::task_activity::record_task_transition(before, after);
        let Some(notification) = notification_for(before, after) else {
            return;
        };
        let slot = SINK.get_or_init(|| Mutex::new(None));
        if let Some(sink) = slot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
        {
            sink.notify(notification);
        }
    }
}

pub fn notification_for(before: TaskStatus, after: &Task) -> Option<Notification> {
    if before == after.status() {
        return None;
    }
    let (title, level) = match after.status() {
        TaskStatus::AwaitingDocumentReview => ("任务待审阅", NotificationLevel::Info),
        TaskStatus::Completed => ("任务完成", NotificationLevel::Success),
        TaskStatus::Blocked => ("任务阻塞", NotificationLevel::Warning),
        TaskStatus::Cancelled => ("任务已取消", NotificationLevel::Info),
        _ => return None,
    };
    let assignee = after
        .assignee_id()
        .map_or_else(|| "未分配".to_owned(), |id| id.as_str().to_owned());
    let mut body = format!("{assignee} · {}", after.title());
    if let Some(project) = after.project_id() {
        body.push_str(&format!(" · {project}"));
    }
    let compact = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut preview: String = compact.chars().take(PREVIEW_CHARS).collect();
    if compact.chars().count() > PREVIEW_CHARS {
        preview.push('…');
    }
    Some(
        Notification::new(title, preview)
            .with_level(level)
            .with_tag(format!("company-task:{}", after.id()))
            .with_action(format!("task:{}", after.id())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::task::Task;

    #[test]
    fn builds_notification_only_for_notifiable_transitions() {
        let mut task = Task::new("完成日语打卡功能", None, None, Vec::new())
            .unwrap()
            .with_project(Some("PRJ-0003".into()));
        task.block("等待依赖").unwrap();
        let notification =
            notification_for(TaskStatus::Proposed, &task).expect("blocked notification");
        assert_eq!(notification.title, "任务阻塞");
        assert_eq!(notification.level, NotificationLevel::Warning);
        assert_eq!(
            notification.tag.as_deref(),
            Some(format!("company-task:{}", task.id()).as_str())
        );
        assert_eq!(
            notification.action.as_deref(),
            Some(format!("task:{}", task.id()).as_str())
        );
        assert!(notification.title == "任务阻塞");
        assert!(notification_for(TaskStatus::Proposed, &task).is_some());
        assert!(notification_for(TaskStatus::Blocked, &task).is_none());
    }
}
