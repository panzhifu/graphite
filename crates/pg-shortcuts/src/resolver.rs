use std::time::{Duration, Instant};

use crate::{ActionId, Chord, ContextId, KeyCombo, Keymap};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveResult {
    Action(ActionId),
    Pending,
    None,
}

struct PendingState {
    chord: Chord,
    started_at: Instant,
}

/// Chord parser with an injectable clock for deterministic timeout tests.
pub struct Resolver<'a> {
    keymap: &'a Keymap,
    timeout: Duration,
    clock: Box<dyn Fn() -> Instant>,
    pending: Option<PendingState>,
}

impl<'a> Resolver<'a> {
    pub fn new(
        keymap: &'a Keymap,
        timeout: Duration,
        clock: impl Fn() -> Instant + 'static,
    ) -> Self {
        Self {
            keymap,
            timeout,
            clock: Box::new(clock),
            pending: None,
        }
    }

    pub fn with_default_clock(keymap: &'a Keymap, timeout: Duration) -> Self {
        Self::new(keymap, timeout, Instant::now)
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn feed(&mut self, combo: KeyCombo, context: &ContextId) -> ResolveResult {
        if self.pending.as_ref().is_some_and(|pending| {
            (self.clock)().duration_since(pending.started_at) >= self.timeout
        }) {
            self.pending = None;
        }

        match self.pending.take() {
            Some(pending) => {
                let mut chord = pending.chord;
                chord.0.push(combo);
                if let Some(action) = self.keymap.action_for(&chord, context) {
                    return ResolveResult::Action(action.clone());
                }
                if self.keymap.has_longer_prefix(&chord, context) {
                    self.pending = Some(PendingState {
                        chord,
                        started_at: (self.clock)(),
                    });
                    return ResolveResult::Pending;
                }
                // No match: don't swallow the key; re-parse it from scratch.
                self.resolve_fresh(last_combo(&chord), context)
            }
            None => self.resolve_fresh(combo, context),
        }
    }

    fn resolve_fresh(&mut self, combo: KeyCombo, context: &ContextId) -> ResolveResult {
        let chord = Chord::single(combo);
        // Shortcut-first semantics: if the single combo has its own binding,
        // fire it immediately even when it is also a chord prefix.
        if let Some(action) = self.keymap.action_for(&chord, context) {
            return ResolveResult::Action(action.clone());
        }
        if self.keymap.has_longer_prefix(&chord, context) {
            self.pending = Some(PendingState {
                chord,
                started_at: (self.clock)(),
            });
            return ResolveResult::Pending;
        }
        ResolveResult::None
    }
}

/// Return the last combo of a chord. Only called for non-empty chords.
fn last_combo(chord: &Chord) -> KeyCombo {
    *chord.0.last().expect("chord is non-empty while resolving")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::str::FromStr;

    fn combo(value: &str) -> KeyCombo {
        KeyCombo::from_str(value).unwrap()
    }

    fn chord(value: &str) -> Chord {
        Chord::from_str(value).unwrap()
    }

    #[test]
    fn chord_resolves_in_two_steps() {
        let map = Keymap::default_keymap();
        let global = ContextId::new(contexts::GLOBAL);
        let mut resolver = Resolver::with_default_clock(&map, Duration::from_secs(1));
        assert_eq!(
            resolver.feed(combo("Ctrl+K"), &global),
            ResolveResult::Pending
        );
        assert!(resolver.is_pending());
        assert_eq!(
            resolver.feed(combo("Ctrl+S"), &global),
            ResolveResult::Action(ActionId::new(crate::actions::SAVE_AS))
        );
        assert!(!resolver.is_pending());
    }

    #[test]
    fn cancel_resets_pending() {
        let map = Keymap::default_keymap();
        let global = ContextId::new(contexts::GLOBAL);
        let mut resolver = Resolver::with_default_clock(&map, Duration::from_secs(1));
        assert_eq!(
            resolver.feed(combo("Ctrl+K"), &global),
            ResolveResult::Pending
        );
        resolver.cancel();
        assert_eq!(
            resolver.feed(combo("Ctrl+S"), &global),
            ResolveResult::Action(ActionId::new(crate::actions::SAVE))
        );
    }

    #[test]
    fn wrong_key_restarts_parsing_without_swallowing() {
        let mut map = Keymap::new();
        let global = ContextId::new(contexts::GLOBAL);
        map.bind(
            chord("Ctrl+K, Ctrl+S"),
            ActionId::new("chord"),
            global.clone(),
        )
        .unwrap();
        map.bind(chord("Ctrl+D"), ActionId::new("shortcut"), global.clone())
            .unwrap();
        let mut resolver = Resolver::with_default_clock(&map, Duration::from_secs(1));
        assert_eq!(
            resolver.feed(combo("Ctrl+K"), &global),
            ResolveResult::Pending
        );
        assert_eq!(
            resolver.feed(combo("Ctrl+D"), &global),
            ResolveResult::Action(ActionId::new("shortcut"))
        );
    }

    #[test]
    fn short_key_wins_over_prefix() {
        let mut map = Keymap::new();
        let global = ContextId::new(contexts::GLOBAL);
        map.bind(chord("Ctrl+K"), ActionId::new("short"), global.clone())
            .unwrap();
        map.bind(
            chord("Ctrl+K, Ctrl+S"),
            ActionId::new("long"),
            global.clone(),
        )
        .unwrap();
        let mut resolver = Resolver::with_default_clock(&map, Duration::from_secs(1));
        assert_eq!(
            resolver.feed(combo("Ctrl+K"), &global),
            ResolveResult::Action(ActionId::new("short"))
        );
    }

    #[test]
    fn timeout_cancels_pending() {
        let mut map = Keymap::new();
        let global = ContextId::new(contexts::GLOBAL);
        map.bind(
            chord("Ctrl+K, Ctrl+S"),
            ActionId::new("chord"),
            global.clone(),
        )
        .unwrap();
        let (offset, clock) = fake_clock();
        let mut resolver = Resolver::new(&map, Duration::from_millis(500), clock);
        assert_eq!(
            resolver.feed(combo("Ctrl+K"), &global),
            ResolveResult::Pending
        );
        offset.set(600);
        assert_eq!(resolver.feed(combo("Ctrl+S"), &global), ResolveResult::None);
    }

    fn fake_clock() -> (Rc<Cell<u64>>, impl Fn() -> Instant) {
        let offset = Rc::new(Cell::new(0u64));
        let base = Instant::now();
        let clock_offset = Rc::clone(&offset);
        let clock = move || base + Duration::from_millis(clock_offset.get());
        (offset, clock)
    }
}
