//! In-flight user interjections delivered into a running turn at step boundaries.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use crate::vision::ModelImage;

/// One user message sent while a turn is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interjection {
    pub text: String,
    pub images: Vec<ModelImage>,
}

impl Interjection {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
        }
    }
}

/// Identity of one in-flight interjection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InterjectionId(u64);

impl InterjectionId {
    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Default)]
struct State {
    next_id: u64,
    items: VecDeque<(InterjectionId, Interjection)>,
}

/// Transient buffer owned by the host that started a turn.
///
/// The host pushes interjections from its own thread; the agent loop drains
/// them at step boundaries through [`crate::AgentLoop::with_interjections`].
/// Entries never survive a completed turn as a queue: leftovers are reclaimed
/// by the host only to restore unsent text or start an immediate follow-up.
#[derive(Debug, Default, Clone)]
pub struct InterjectionBuffer(Arc<Mutex<State>>);

impl InterjectionBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, interjection: Interjection) -> InterjectionId {
        let mut state = self.lock();
        let id = InterjectionId(state.next_id);
        state.next_id += 1;
        state.items.push_back((id, interjection));
        id
    }

    pub fn is_empty(&self) -> bool {
        self.lock().items.is_empty()
    }

    pub(crate) fn has_items(&self) -> bool {
        !self.lock().items.is_empty()
    }

    /// Removes and returns every in-flight interjection in send order.
    pub fn drain(&self) -> Vec<(InterjectionId, Interjection)> {
        let mut state = self.lock();
        state.items.drain(..).collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_one_buffer_in_order() {
        let buffer = InterjectionBuffer::new();
        let host = buffer.clone();

        let first = buffer.push(Interjection::text("first"));
        let second = buffer.push(Interjection::text("second"));

        assert_ne!(first, second);
        assert!(!buffer.is_empty());
        assert_eq!(
            host.drain(),
            vec![
                (first, Interjection::text("first")),
                (second, Interjection::text("second"))
            ]
        );
        assert!(buffer.is_empty());
    }

    #[test]
    fn drain_empties_the_buffer_and_keeps_ids_monotonic() {
        let buffer = InterjectionBuffer::new();
        let first = buffer.push(Interjection::text("first"));
        let second = buffer.push(Interjection::text("second"));

        let drained = buffer.drain();
        assert_eq!(
            drained,
            vec![
                (first, Interjection::text("first")),
                (second, Interjection::text("second"))
            ]
        );
        assert!(!buffer.has_items());

        let third = buffer.push(Interjection::text("third"));
        assert_eq!(third.get(), second.get() + 1);
    }
}
