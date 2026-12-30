//! Unread employee-message badge state and lightweight polling.

use super::EmployeeView;
use crate::company_workbench::message_bus::MessageBus;
use gpui_kit::{AnyWindowHandle, Context};
use std::collections::HashMap;
use std::time::Duration;

impl EmployeeView {
    pub(super) fn unread_count(&self, employee_id: &str) -> usize {
        self.unread_messages.get(employee_id).copied().unwrap_or(0)
    }

    pub(super) fn refresh_unread_counts(&mut self, cx: &mut Context<Self>) {
        let counts = read_unread_counts();
        if self.unread_messages != counts {
            self.unread_messages = counts;
            cx.notify();
        }
    }

    pub(super) fn mark_employee_messages_read(
        &mut self,
        employee_id: &str,
        cx: &mut Context<Self>,
    ) {
        let root = pg_config::FileConfigStore::default_directory();
        let path = root.join("agent-company/agent_company.db");
        if path.exists()
            && let Ok(bus) = MessageBus::open(&path)
        {
            let _ = bus.mark_read(employee_id);
        }
        self.refresh_unread_counts(cx);
    }

    pub(super) fn start_unread_poll(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let notifications = self.notifications.clone();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(800))
                    .await;
                let Ok(has_pending) = weak.update(cx, |view, cx| {
                    view.refresh_unread_counts(cx);
                    view.flush_tts_errors();
                    #[cfg(feature = "agent")]
                    view.refresh_chat_timeline_if_active(cx);
                    view.notifications.has_pending()
                }) else {
                    break;
                };
                if has_pending {
                    let _ = window.update(cx, |_, window, app| {
                        notifications.flush(window, app);
                    });
                }
                let actions = notifications.drain_actions();
                if !actions.is_empty() {
                    let weak = weak.clone();
                    let _ = window.update(cx, |_, window, app| {
                        let _ = weak.update(app, |view, cx| {
                            for action in &actions {
                                view.handle_notification_action(action, window, cx);
                            }
                        });
                    });
                }
            }
        })
        .detach();
    }
}

fn read_unread_counts() -> HashMap<String, usize> {
    let root = pg_config::FileConfigStore::default_directory();
    let path = root.join("agent-company/agent_company.db");
    if !path.exists() {
        return HashMap::new();
    }
    MessageBus::open(&path)
        .and_then(|bus| bus.unread_counts())
        .unwrap_or_default()
}
