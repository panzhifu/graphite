//! Platform-agnostic notification contract.
//!
//! Applications decide when a notification is warranted and supply the visible
//! content. Hosts inject a [`NotificationSink`] implementation; this crate
//! holds no UI, platform, or business state.

/// Visual severity of a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// A user-facing notification requested by an application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub level: NotificationLevel,
    /// Stable key for replacing or coalescing related notifications.
    pub tag: Option<String>,
    /// Optional host-defined action string delivered when the notification is clicked.
    pub action: Option<String>,
}

impl Notification {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            level: NotificationLevel::Info,
            tag: None,
            action: None,
        }
    }

    pub fn with_level(mut self, level: NotificationLevel) -> Self {
        self.level = level;
        self
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = Some(tag.into());
        self
    }

    pub fn with_action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    pub fn is_empty(&self) -> bool {
        self.title.trim().is_empty() && self.body.trim().is_empty()
    }
}

/// Delivery port implemented by a host (for example a GPUI adapter).
///
/// Delivery is best-effort and must not block the caller; failures must not
/// fail the business operation that requested the notification.
pub trait NotificationSink: Send + Sync {
    fn notify(&self, notification: Notification);
}

/// Sink used by headless hosts, disabled configurations, and tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopSink;

impl NotificationSink for NoopSink {
    fn notify(&self, _: Notification) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_sets_fields_and_empty_detection() {
        let notification = Notification::new("任务更新", "已完成")
            .with_level(NotificationLevel::Success)
            .with_tag("task:1")
            .with_action("task:1");
        assert_eq!(notification.title, "任务更新");
        assert_eq!(notification.body, "已完成");
        assert_eq!(notification.level, NotificationLevel::Success);
        assert_eq!(notification.tag.as_deref(), Some("task:1"));
        assert_eq!(notification.action.as_deref(), Some("task:1"));
        assert!(!notification.is_empty());
        assert!(Notification::new("  ", "\n").is_empty());
    }

    #[test]
    fn noop_sink_accepts_notifications() {
        let sink = NoopSink;
        sink.notify(Notification::new("title", "body"));
    }
}
