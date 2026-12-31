//! Prompt input history for the employee chat composer (pi-style up/down
//! navigation with draft preservation and deduplication).

use super::super::EmployeeView;
use super::message_panel::latest_message_id;
use super::session;
use gpui_kit::{Context, Window};
use pg_agent_core::{Session, SessionEvent, SessionId};

const MAX_HISTORY: usize = 100;

#[derive(Clone)]
pub(super) struct Draft {
    text: String,
    line: usize,
    column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CursorPlacement {
    Start,
    End,
    Position { line: usize, column: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HistorySelection {
    pub(super) text: String,
    pub(super) placement: CursorPlacement,
}

#[derive(Default)]
pub(super) struct InputHistory {
    /// Newest prompt first.
    entries: Vec<String>,
    /// `None` when not browsing; `0` is the newest entry.
    index: Option<usize>,
    draft: Option<Draft>,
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

    pub(super) fn is_browsing(&self) -> bool {
        self.index.is_some()
    }

    pub(super) fn previous(
        &mut self,
        current: &str,
        line: usize,
        column: usize,
    ) -> Option<HistorySelection> {
        if self.entries.is_empty() {
            return None;
        }
        let next = match self.index {
            None => {
                self.draft = Some(Draft {
                    text: current.to_owned(),
                    line,
                    column,
                });
                0
            }
            Some(index) if index + 1 < self.entries.len() => index + 1,
            Some(_) => return None,
        };
        self.index = Some(next);
        Some(HistorySelection {
            text: self.entries[next].clone(),
            placement: CursorPlacement::Start,
        })
    }

    pub(super) fn next(&mut self) -> Option<HistorySelection> {
        let index = self.index?;
        if index == 0 {
            self.index = None;
            return Some(match self.draft.take() {
                Some(draft) => HistorySelection {
                    text: draft.text,
                    placement: CursorPlacement::Position {
                        line: draft.line,
                        column: draft.column,
                    },
                },
                None => HistorySelection {
                    text: String::new(),
                    placement: CursorPlacement::Start,
                },
            });
        }
        let next = index - 1;
        self.index = Some(next);
        Some(HistorySelection {
            text: self.entries[next].clone(),
            placement: CursorPlacement::End,
        })
    }
}

fn cursor_position(
    placement: &CursorPlacement,
    text: &str,
) -> gpui_kit::component::input::Position {
    match placement {
        CursorPlacement::Start => gpui_kit::component::input::Position::new(0, 0),
        CursorPlacement::End => {
            let line = text.lines().count().saturating_sub(1);
            let column = text
                .lines()
                .last()
                .map(|value| value.chars().count())
                .unwrap_or(0);
            gpui_kit::component::input::Position::new(line as u32, column as u32)
        }
        CursorPlacement::Position { line, column } => {
            gpui_kit::component::input::Position::new(*line as u32, *column as u32)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UpDecision {
    History,
    LineStart,
    CursorUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DownDecision {
    History,
    LineEnd,
    CursorDown,
}

/// Pi-style Up handling: history only on the first line when the editor is
/// empty, already browsing history, or the cursor is at column 0.
pub(super) fn decide_up(value: &str, line: usize, column: usize, browsing: bool) -> UpDecision {
    if line == 0 {
        if value.is_empty() || browsing || column == 0 {
            UpDecision::History
        } else {
            UpDecision::LineStart
        }
    } else {
        UpDecision::CursorUp
    }
}

/// Pi-style Down handling: history only while browsing and on the last line.
pub(super) fn decide_down(value: &str, line: usize, browsing: bool) -> DownDecision {
    let last_line = value.lines().count().max(1).saturating_sub(1);
    if browsing && line >= last_line {
        DownDecision::History
    } else if line >= last_line {
        DownDecision::LineEnd
    } else {
        DownDecision::CursorDown
    }
}

impl EmployeeView {
    fn apply_history_selection(
        &mut self,
        selection: HistorySelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let position = cursor_position(&selection.placement, &selection.text);
        input.update(cx, |input, cx| {
            input.set_value(selection.text.clone(), window, cx);
            input.set_cursor_position(position, window, cx);
        });
        cx.notify();
    }

    pub(super) fn chat_history_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slash_menu_move(true, cx) {
            return;
        }
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let value = input.read(cx).value().to_string();
        let cursor = input.read(cx).cursor_position();
        let line = cursor.line as usize;
        let column = cursor.character as usize;
        let browsing = self.chat.history.is_browsing();
        match decide_up(&value, line, column, browsing) {
            UpDecision::History => {
                let current = value;
                if let Some(selection) = self.chat.history.previous(&current, line, column) {
                    self.apply_history_selection(selection, window, cx);
                }
            }
            UpDecision::LineStart => {
                input.update(cx, |input, cx| {
                    input.set_cursor_position(
                        gpui_kit::component::input::Position::new(cursor.line, 0),
                        window,
                        cx,
                    );
                });
            }
            UpDecision::CursorUp => {
                window.dispatch_action(Box::new(gpui_kit::component::input::MoveUp), cx);
            }
        }
    }

    pub(super) fn chat_history_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slash_menu_move(false, cx) {
            return;
        }
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let value = input.read(cx).value().to_string();
        let cursor = input.read(cx).cursor_position();
        let line = cursor.line as usize;
        let browsing = self.chat.history.is_browsing();
        match decide_down(&value, line, browsing) {
            DownDecision::History => {
                if let Some(selection) = self.chat.history.next() {
                    self.apply_history_selection(selection, window, cx);
                }
            }
            DownDecision::LineEnd => {
                window.dispatch_action(Box::new(gpui_kit::component::input::MoveToEndOfLine), cx);
            }
            DownDecision::CursorDown => {
                window.dispatch_action(Box::new(gpui_kit::component::input::MoveDown), cx);
            }
        }
    }

    pub(super) fn chat_history_previous_direct(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.slash_menu_move(true, cx) {
            return;
        }
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let value = input.read(cx).value().to_string();
        let cursor = input.read(cx).cursor_position();
        if let Some(selection) =
            self.chat
                .history
                .previous(&value, cursor.line as usize, cursor.character as usize)
        {
            self.apply_history_selection(selection, window, cx);
        }
    }

    pub(super) fn chat_history_next_direct(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slash_menu_move(false, cx) {
            return;
        }
        if let Some(selection) = self.chat.history.next() {
            self.apply_history_selection(selection, window, cx);
        }
    }

    pub(super) fn new_chat_session(&mut self, cx: &mut Context<Self>) {
        if self.chat.streaming {
            return;
        }
        let Some(target) = self.chat.target.clone() else {
            return;
        };
        let mut fresh = Session::new(SessionId::generate());
        let floor = latest_message_id();
        fresh.append(SessionEvent::TimelineReset { message_id: floor });
        if let Err(error) = session::save(&target.id, &fresh) {
            self.chat.error = Some(format!("创建新会话失败 · {error}"));
            return;
        }
        self.chat.session = fresh;
        self.chat.session_request = self.chat.session_request.wrapping_add(1);
        self.chat.loading_session = false;
        self.chat.messages.clear();
        self.chat.message_entries.clear();
        self.chat.timeline_cache.clear();
        self.chat.timeline_key = None;
        self.chat.visible_limit = 24;
        self.chat.expanded_tool_groups.clear();
        self.chat.expanded_tools.clear();
        self.chat.metrics_dirty = true;
        self.chat.message_floor_id = floor;
        self.chat.follow_bottom = true;
        self.chat.history.clear();
        self.chat.error = None;
        self.chat.approval = None;
        self.chat.context_open = false;
        self.chat.slash_menu.close();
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
        assert_eq!(
            history.previous("draft", 0, 5),
            Some(HistorySelection {
                text: "second".into(),
                placement: CursorPlacement::Start
            })
        );
        assert_eq!(history.previous("ignored", 0, 0).unwrap().text, "first");
        assert!(history.is_browsing());
        assert_eq!(history.previous("ignored", 0, 0), None);
        assert_eq!(history.next().unwrap().text, "second");
        assert_eq!(
            history.next(),
            Some(HistorySelection {
                text: "draft".into(),
                placement: CursorPlacement::Position { line: 0, column: 5 }
            })
        );
        assert!(!history.is_browsing());
        assert_eq!(history.next(), None);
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
        assert_eq!(history.previous("", 0, 0).unwrap().text, "two");
        assert_eq!(history.previous("", 0, 0).unwrap().text, "one");
    }
}

#[cfg(test)]
mod decision_tests {
    use super::*;

    #[test]
    fn up_enters_history_only_at_first_line_boundary_or_when_empty_or_browsing() {
        assert_eq!(decide_up("", 0, 0, false), UpDecision::History);
        assert_eq!(decide_up("draft", 0, 5, false), UpDecision::LineStart);
        assert_eq!(decide_up("draft", 0, 0, false), UpDecision::History);
        assert_eq!(decide_up("draft", 0, 5, true), UpDecision::History);
        assert_eq!(
            decide_up(
                "line1
line2",
                1,
                5,
                false
            ),
            UpDecision::CursorUp
        );
    }

    #[test]
    fn down_navigates_history_only_on_last_line_while_browsing() {
        assert_eq!(
            decide_down(
                "line1
line2",
                0,
                false
            ),
            DownDecision::CursorDown
        );
        assert_eq!(
            decide_down(
                "line1
line2",
                1,
                false
            ),
            DownDecision::LineEnd
        );
        assert_eq!(
            decide_down(
                "line1
line2",
                0,
                true
            ),
            DownDecision::CursorDown
        );
        assert_eq!(
            decide_down(
                "line1
line2",
                1,
                true
            ),
            DownDecision::History
        );
        assert_eq!(decide_down("single", 0, true), DownDecision::History);
        assert_eq!(decide_down("single", 0, false), DownDecision::LineEnd);
    }
}
