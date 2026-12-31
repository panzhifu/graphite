//! Host handling for clicked notification actions.

use super::EmployeeView;
use crate::company_workbench::model::TaskId;
use gpui_kit::{Context, Window};
use pg_notify::{Notification, NotificationLevel};
use std::time::Instant;

const PREVIEW_CHARS: usize = 120;

pub(super) fn chat_reply_notification(employee_id: &str, name: &str, reply: &str) -> Notification {
    let compact = reply.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut body: String = compact.chars().take(PREVIEW_CHARS).collect();
    if compact.chars().count() > PREVIEW_CHARS {
        body.push('…');
    }
    Notification::new(format!("{name} 回复了"), body)
        .with_level(NotificationLevel::Info)
        .with_tag(format!("company-chat:{employee_id}"))
        .with_action(format!("agent:{employee_id}"))
}

impl EmployeeView {
    pub(super) fn handle_notification_action(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = action.strip_prefix("task:") {
            let Ok(task_id) = TaskId::parse(id) else {
                return;
            };
            self.open_task_panel_at_task(task_id, window, cx);
            return;
        }
        if let Some(id) = action.strip_prefix("agent:") {
            #[cfg(feature = "agent")]
            {
                let Some(index) = self.employees.iter().position(|person| person.id == id) else {
                    return;
                };
                self.panel = None;
                self.task_panel = None;
                self.document_panel = None;
                self.asset_panel = None;
                self.skill_market_panel = None;
                self.plugin_panel = None;
                self.project_canvas = None;
                self.project_diff = None;
                let spot = self
                    .scene
                    .spots()
                    .into_iter()
                    .find(|spot| spot.index == index);
                if let Some(spot) = spot {
                    self.scene.down(spot.x, spot.y, Some(index));
                    self.scene.up(spot.x, spot.y, Some(index), Instant::now());
                }
                self.open_chat(index, window, cx);
            }
            #[cfg(not(feature = "agent"))]
            let _ = (id, window, cx);
        }
    }
}
