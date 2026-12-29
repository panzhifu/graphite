//! User messages queued for a running turn and delivered at step boundaries.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use crate::vision::ModelImage;

/// One user message waiting to enter a running turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserInput {
    pub text: String,
    pub images: Vec<ModelImage>,
}

impl UserInput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
        }
    }
}

/// Identity of a queued message inside one [`PendingInput`] handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InputId(u64);

impl InputId {
    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Default)]
struct State {
    next_id: u64,
    queue: VecDeque<(InputId, UserInput)>,
}

/// Queue of user input owned by the host that started a turn.
///
/// The host pushes and cancels entries from its own thread; the agent loop
/// drains them at step boundaries through [`crate::AgentLoop::with_pending_input`].
/// The host keeps the same handle to snapshot pending entries for display and to
/// take what is still queued when the turn ends or is cancelled. Entries never
/// leave this handle on their own.
#[derive(Debug, Default, Clone)]
pub struct PendingInput(Arc<Mutex<State>>);

impl PendingInput {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, input: UserInput) -> InputId {
        let mut state = self.lock();
        let id = InputId(state.next_id);
        state.next_id += 1;
        state.queue.push_back((id, input));
        id
    }

    /// Removes a still-queued message. Returns `false` when it was already
    /// delivered or cancelled.
    pub fn cancel(&self, id: InputId) -> bool {
        let mut state = self.lock();
        let Some(index) = state.queue.iter().position(|(queued, _)| *queued == id) else {
            return false;
        };
        state.queue.remove(index);
        true
    }

    pub fn snapshot(&self) -> Vec<(InputId, UserInput)> {
        self.lock().queue.iter().cloned().collect()
    }

    /// Pops the oldest queued message. The host uses it to start the next turn
    /// from a leftover queue without waiting for a step boundary.
    pub fn take_front(&self) -> Option<(InputId, UserInput)> {
        self.lock().queue.pop_front()
    }

    /// Shared turn-end policy: a turn that succeeded continues with the queue
    /// head, while a cancelled or failed turn leaves the queue parked for the
    /// host to decide.
    pub fn next_turn_after<T, E>(&self, result: &Result<T, E>) -> Option<(InputId, UserInput)> {
        result.as_ref().ok()?;
        self.take_front()
    }

    pub(crate) fn has_items(&self) -> bool {
        !self.lock().queue.is_empty()
    }

    pub(crate) fn drain(&self) -> Vec<(InputId, UserInput)> {
        let mut state = self.lock();
        state.queue.drain(..).collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_one_queue_in_order() {
        let pending = PendingInput::new();
        let host = pending.clone();

        let first = pending.push(UserInput::text("first"));
        let second = pending.push(UserInput::text("second"));

        assert_ne!(first, second);
        assert!(pending.has_items());
        assert_eq!(
            host.snapshot()
                .into_iter()
                .map(|(id, input)| (id, input.text))
                .collect::<Vec<_>>(),
            vec![(first, "first".to_owned()), (second, "second".to_owned())]
        );
    }

    #[test]
    fn cancel_only_removes_queued_entries() {
        let pending = PendingInput::new();
        let first = pending.push(UserInput::text("first"));
        let second = pending.push(UserInput::text("second"));

        assert!(pending.cancel(first));
        assert!(!pending.cancel(first));
        assert_eq!(pending.snapshot().len(), 1);
        assert_eq!(
            pending.take_front(),
            Some((second, UserInput::text("second")))
        );
        assert!(!pending.has_items());
        assert_eq!(pending.take_front(), None);
    }

    #[test]
    fn drain_empties_the_queue_and_keeps_ids_monotonic() {
        let pending = PendingInput::new();
        let first = pending.push(UserInput::text("first"));
        let second = pending.push(UserInput::text("second"));

        let drained = pending.drain();
        assert_eq!(
            drained,
            vec![
                (first, UserInput::text("first")),
                (second, UserInput::text("second"))
            ]
        );
        assert!(!pending.has_items());

        let third = pending.push(UserInput::text("third"));
        assert_eq!(third.get(), second.get() + 1);
    }

    #[test]
    fn next_turn_after_only_continues_a_successful_turn() {
        let pending = PendingInput::new();
        let kept = pending.push(UserInput::text("kept"));

        assert_eq!(pending.next_turn_after::<(), &str>(&Err("cancelled")), None);
        assert_eq!(pending.snapshot().len(), 1);

        assert_eq!(
            pending.next_turn_after(&Ok::<u8, ()>(1)),
            Some((kept, UserInput::text("kept")))
        );
        assert!(!pending.has_items());
        assert!(!pending.cancel(kept));
    }
}
