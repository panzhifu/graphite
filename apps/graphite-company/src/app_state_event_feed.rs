//! AppState event-feed state and read-only refresh logic.

use crate::app_state::AppState;
use crate::event_feed::{EVENT_FEED_LIMIT, EventFeedLine};

impl AppState {
    /// Refresh the read-only status-bar feed from unseen document events.
    /// The engine is never written and the UI caller only needs to notify when
    /// this returns true.
    pub(crate) fn refresh_event_feed(&mut self) -> bool {
        let change_count = self.engine.document().change_count();
        if change_count == self.last_event_change_count {
            return false;
        }
        let events = self.consume_events_since();
        self.last_event_change_count = change_count;
        if events.is_empty() {
            return false;
        }
        self.event_feed
            .extend(events.iter().map(EventFeedLine::new));
        if self.event_feed.len() > EVENT_FEED_LIMIT {
            self.event_feed
                .drain(..self.event_feed.len() - EVENT_FEED_LIMIT);
        }
        true
    }
}
