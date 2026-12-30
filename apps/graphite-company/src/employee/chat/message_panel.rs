//! Persistent employee-message loading for the unified chat timeline.

use super::super::EmployeeView;
use crate::company_workbench::canvas_task_repository::CanvasTaskRepository;
use crate::company_workbench::ledger::TaskLedger;
use crate::company_workbench::message_bus::{MessageBus, MessageRecord};
use crate::company_workbench::workspace_store::CompanyWorkspace;
use gpui_kit::Context;
use std::collections::HashMap;

pub(super) fn session_timeline_floor(session: &pg_agent_core::Session) -> i64 {
    session
        .events()
        .filter_map(|event| match event {
            pg_agent_core::SessionEvent::TimelineReset { message_id } => Some(*message_id),
            _ => None,
        })
        .last()
        .unwrap_or(0)
}

pub(super) fn latest_message_id() -> i64 {
    let root = pg_config::FileConfigStore::default_directory();
    let path = root.join("agent-company/agent_company.db");
    if !path.exists() {
        return 0;
    }
    MessageBus::open(&path)
        .and_then(|bus| bus.latest_message_id())
        .unwrap_or(0)
}

impl EmployeeView {
    fn filtered_messages(&self, employee_id: &str) -> Result<Vec<MessageRecord>, String> {
        let mut entries = load_employee_messages(employee_id)?;
        entries.retain(|record| record.message_id > self.chat.message_floor_id);
        Ok(entries)
    }

    /// Load the persistent peer messages for the active chat target.
    pub(super) fn refresh_chat_timeline(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.chat.target.as_ref() else {
            return;
        };
        let Ok(entries) = self.filtered_messages(&target.id) else {
            return;
        };
        if entries != self.chat.message_entries {
            self.chat.message_entries = entries;
            self.follow_chat_bottom();
            cx.notify();
        }
    }

    /// Called by the unread poll; refreshes the active timeline and clears
    /// unread peer messages while the conversation is open.
    pub(crate) fn refresh_chat_timeline_if_active(&mut self, cx: &mut Context<Self>) {
        if !self.chat.visible {
            return;
        }
        let Some(target) = self.chat.target.clone() else {
            return;
        };
        let Ok(entries) = self.filtered_messages(&target.id) else {
            return;
        };
        if entries != self.chat.message_entries {
            self.chat.message_entries = entries;
            self.follow_chat_bottom();
            let root = pg_config::FileConfigStore::default_directory();
            let path = root.join("agent-company/agent_company.db");
            if path.exists()
                && let Ok(bus) = MessageBus::open(&path)
            {
                let _ = bus.mark_read(&target.id);
            }
            self.refresh_unread_counts(cx);
            cx.notify();
        }
    }
}

pub(super) fn load_employee_messages(employee_id: &str) -> Result<Vec<MessageRecord>, String> {
    let root = pg_config::FileConfigStore::default_directory();
    let path = root.join("agent-company/agent_company.db");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bus = MessageBus::open(&path).map_err(|error| error.to_string())?;
    let mut messages = bus
        .involving(employee_id, 100)
        .map_err(|error| error.to_string())?;
    if messages.iter().any(|message| message.task_id.is_some()) {
        let workspace = CompanyWorkspace::new(&root);
        if let Ok(repository) = CanvasTaskRepository::open_in_workspace(&workspace)
            && let Ok(tasks) = TaskLedger::new(repository).list()
        {
            let summaries: HashMap<String, (String, String)> = tasks
                .into_iter()
                .map(|task| {
                    (
                        task.id().to_string(),
                        (task.title().to_owned(), task.status().to_string()),
                    )
                })
                .collect();
            for message in &mut messages {
                if let Some(id) = message.task_id.as_deref()
                    && let Some((title, status)) = summaries.get(id)
                {
                    message.task_title = Some(title.clone());
                    message.task_status = Some(status.clone());
                }
            }
        }
    }
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_core::{Session, SessionEvent, SessionId};

    #[test]
    fn session_timeline_floor_uses_latest_reset_event() {
        let mut session = Session::new(SessionId::new("s"));
        session.append(SessionEvent::User { text: "old".into() });
        assert_eq!(session_timeline_floor(&session), 0);
        session.append(SessionEvent::TimelineReset { message_id: 12 });
        session.append(SessionEvent::User { text: "new".into() });
        assert_eq!(session_timeline_floor(&session), 12);
    }
}
