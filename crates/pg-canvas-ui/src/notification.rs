//! GPUI adapter for the platform-agnostic notification contract.
//!
//! Background workers push into the sink's thread-safe queue; the UI host
//! flushes queued notifications on the foreground thread with a live window,
//! delegating presentation to `gpui-component` and GPUI system notifications.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::{
    Notification as GpuiNotification, NotificationDelivery, NotificationType,
};
use gpui_kit::{App, Window};
use pg_notify::{Notification, NotificationLevel, NotificationSink};

struct GpuiNotificationTag;

/// Thread-safe queue of notifications waiting for foreground delivery.
#[derive(Clone, Default)]
pub struct GpuiNotificationSink {
    pending: Arc<Mutex<VecDeque<Notification>>>,
    actions: Arc<Mutex<VecDeque<String>>>,
}

impl GpuiNotificationSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_pending(&self) -> bool {
        !self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_empty()
    }

    /// Take pending click actions recorded by delivered notifications.
    pub fn drain_actions(&self) -> Vec<String> {
        let mut actions = self
            .actions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        actions.drain(..).collect()
    }

    fn queue_action(&self, action: String) {
        self.actions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push_back(action);
    }

    /// Deliver all queued notifications using the given window.
    ///
    /// An active window only shows an in-app toast; an inactive window also
    /// posts to the operating system notification center.
    pub fn flush(&self, window: &mut Window, cx: &mut App) -> usize {
        let pending = self.take_pending();
        let delivery = if window.is_window_active() {
            NotificationDelivery::InApp
        } else {
            NotificationDelivery::InAppAndSystem
        };
        let mut delivered = 0;
        for notification in pending {
            if notification.is_empty() {
                continue;
            }
            let mut note = GpuiNotification::new()
                .with_type(notification_type(notification.level))
                .delivery(delivery);
            if !notification.title.trim().is_empty() {
                note = note.title(notification.title);
            }
            if !notification.body.trim().is_empty() {
                note = note.message(notification.body);
            }
            if let Some(tag) = notification.tag {
                note = note.id1::<GpuiNotificationTag>(tag);
            }
            if let Some(action) = notification.action {
                let sink = self.clone();
                note = note.on_click(move |_, _, _| sink.queue_action(action.clone()));
            }
            window.push_notification(note, cx);
            delivered += 1;
        }
        delivered
    }

    fn take_pending(&self) -> VecDeque<Notification> {
        std::mem::take(
            &mut *self
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        )
    }
}

impl NotificationSink for GpuiNotificationSink {
    fn notify(&self, notification: Notification) {
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push_back(notification);
    }
}

fn notification_type(level: NotificationLevel) -> NotificationType {
    match level {
        NotificationLevel::Info => NotificationType::Info,
        NotificationLevel::Success => NotificationType::Success,
        NotificationLevel::Warning => NotificationType::Warning,
        NotificationLevel::Error => NotificationType::Error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext as _, Styled as _};

    #[test]
    fn sink_queues_in_order_until_taken() {
        let sink = GpuiNotificationSink::new();
        assert!(!sink.has_pending());
        sink.notify(Notification::new("one", "first"));
        sink.notify(Notification::new("two", "second").with_tag("same"));
        assert!(sink.has_pending());
        let pending = sink.take_pending();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].title, "one");
        assert_eq!(pending[1].tag.as_deref(), Some("same"));
        assert!(!sink.has_pending());
        assert!(sink.drain_actions().is_empty());
        sink.queue_action("task:one".into());
        assert_eq!(sink.drain_actions(), vec!["task:one".to_owned()]);
    }

    #[test]
    fn levels_map_to_gpui_notification_types() {
        assert!(matches!(
            notification_type(NotificationLevel::Info),
            NotificationType::Info
        ));
        assert!(matches!(
            notification_type(NotificationLevel::Success),
            NotificationType::Success
        ));
        assert!(matches!(
            notification_type(NotificationLevel::Warning),
            NotificationType::Warning
        ));
        assert!(matches!(
            notification_type(NotificationLevel::Error),
            NotificationType::Error
        ));
    }

    struct EmptyView;

    impl gpui_kit::Render for EmptyView {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div().size_full()
        }
    }

    #[test]
    fn flush_delivers_queued_notifications_through_gpui() {
        let mut test_cx = gpui_kit::TestAppContext::single();
        test_cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_app_identity("com.graphite.test", "Graphite Test");
        });
        let (_, cx) = test_cx.add_window_view(|window, cx| {
            let view = cx.new(|_| EmptyView);
            gpui_kit::component::Root::new(view, window, cx)
        });
        let sink = GpuiNotificationSink::new();
        sink.notify(Notification::new("任务完成", "reply body").with_tag("thread-1"));
        cx.update(|window, cx| {
            assert_eq!(sink.flush(window, cx), 1);
        });
        let delivered = cx.delivered_system_notifications();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].title.as_ref(), "任务完成");
        assert_eq!(delivered[0].body.as_ref(), "reply body");
        assert!(!sink.has_pending());
    }
}
