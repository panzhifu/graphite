//! Prompt input history for the employee chat composer (pi-style up/down
//! navigation with draft preservation and deduplication).

use super::super::EmployeeView;
use super::session;
use gpui_kit::{Context, Window};
use pg_agent_core::{Session, SessionEvent, SessionId};

const MAX_HISTORY: usize = 100;

#[derive(Default)]
pub(super) struct InputHistory {
    /// Newest prompt first.
    entries: Vec<String>,
    /// `None` when not browsing; `0` is the newest entry.
    index: Option<usize>,
    draft: Option<String>,
}

impl InputHistory {
    pub(super) fn from_session(session: &Session) -> Self {
        let mut history = Self::default();
        for event in session.events() {
            match event {
                SessionEvent::User { text } | SessionEvent::UserWithImages { text, .. } => {
                    history.record_entries_only(text);
                }
                _ => {}
            }
        }
        history
    }

    fn record_entries_only(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(position) = self.entries.iter().position(|entry| entry == trimmed) {
            self.entries.remove(position);
        }
        self.entries.insert(0, trimmed.to_owned());
        if self.entries.len() > MAX_HISTORY {
            self.entries.truncate(MAX_HISTORY);
        }
    }

    pub(super) fn record(&mut self, text: &str) {
        self.record_entries_only(text);
        self.index = None;
        self.draft = None;
    }

    pub(super) fn reset_browse(&mut self) {
        self.index = None;
        self.draft = None;
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.reset_browse();
    }

    pub(super) fn previous(&mut self, current: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let next = match self.index {
            None => {
                self.draft = Some(current.to_owned());
                0
            }
            Some(index) if index + 1 < self.entries.len() => index + 1,
            Some(_) => return None,
        };
        self.index = Some(next);
        Some(self.entries[next].clone())
    }

    pub(super) fn next(&mut self, _current: &str) -> Option<String> {
        let index = self.index?;
        if index == 0 {
            self.index = None;
            return Some(self.draft.take().unwrap_or_default());
        }
        let next = index - 1;
        self.index = Some(next);
        Some(self.entries[next].clone())
    }
}

impl EmployeeView {
    pub(super) fn chat_history_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let current = input.read(cx).value().to_string();
        if let Some(value) = self.chat.history.previous(&current) {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
            cx.notify();
        }
    }

    pub(super) fn chat_history_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let current = input.read(cx).value().to_string();
        if let Some(value) = self.chat.history.next(&current) {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
            cx.notify();
        }
    }

    pub(super) fn new_chat_session(&mut self, cx: &mut Context<Self>) {
        if self.chat.streaming {
            return;
        }
        let Some(target) = self.chat.target.clone() else {
            return;
        };
        let fresh = Session::new(SessionId::generate());
        if let Err(error) = session::save(&target.id, &fresh) {
            self.chat.error = Some(format!("创建新会话失败 · {error}"));
            return;
        }
        self.chat.session = fresh;
        self.chat.messages.clear();
        self.chat.history.clear();
        self.chat.error = None;
        self.chat.notice = None;
        self.chat.approval = None;
        self.chat.context_open = false;
        self.chat.messages_open = false;
        self.chat.generation = self.chat.generation.wrapping_add(1);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_core::SessionId;

    #[test]
    fn navigates_newest_to_oldest_and_restores_draft() {
        let mut history = InputHistory::default();
        history.record("first");
        history.record("second");
        history.record("second");
        assert_eq!(history.previous("draft"), Some("second".into()));
        assert_eq!(history.previous("ignored"), Some("first".into()));
        assert_eq!(history.previous("ignored"), None);
        assert_eq!(history.next("ignored"), Some("second".into()));
        assert_eq!(history.next("ignored"), Some("draft".into()));
        assert_eq!(history.next("ignored"), None);
    }

    #[test]
    fn restores_history_from_session_user_messages() {
        let mut session = Session::new(SessionId::new("s"));
        session.append(SessionEvent::User { text: "one".into() });
        session.append(SessionEvent::Assistant {
            text: "reply".into(),
        });
        session.append(SessionEvent::User { text: "two".into() });
        let mut history = InputHistory::from_session(&session);
        assert_eq!(history.previous(""), Some("two".into()));
        assert_eq!(history.previous(""), Some("one".into()));
    }
}
