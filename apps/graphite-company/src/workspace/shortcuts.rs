//! Keyboard shortcut parsing and dispatch for `Workspace`.

use super::{
    Workspace,
    operations::{self, Action, Dialog},
};
use crate::{
    actions,
    app_state::AppState,
    canvas_view::{canvas_layout, measure_text},
    clipboard_ui::{GpuiClipboard, SystemClipboard},
};
use gpui_kit::{ClipboardEntry, Context, KeyDownEvent, Window};
use pg_interaction::ToolOutcome;
use pg_model::Vector2D;
use pg_shortcuts::{Chord, ContextId, KeyCode, KeyCombo, Modifiers, actions as keys, contexts};
use std::time::{Duration, Instant};

const CHORD_TIMEOUT: Duration = Duration::from_secs(1);

impl Workspace {
    pub(super) fn dispatch_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(combo) = shortcut_combo(&event.keystroke) else {
            self.pending_chord = None;
            return;
        };
        let context = ContextId::new(contexts::CANVAS);
        let now = Instant::now();
        let mut chord = if let Some((first, started)) = self.pending_chord.take() {
            if now.duration_since(started) < CHORD_TIMEOUT {
                Chord(vec![first, combo])
            } else {
                Chord::single(combo)
            }
        } else {
            Chord::single(combo)
        };

        let mut action = self.keymap.action_for(&chord, &context).cloned();
        // A failed chord must not swallow its second key; re-parse it fresh,
        // mirroring pg_shortcuts::Resolver.
        if action.is_none() && chord.0.len() == 2 {
            chord = Chord::single(chord.0[1]);
            action = self.keymap.action_for(&chord, &context).cloned();
        }
        if let Some(action) = action {
            self.pending_chord = None;
            match action.as_str() {
                keys::OPEN_PROJECT => self.choose(operations::Pick::Open, window, cx),
                keys::NEW_PROJECT => self.dialog(Dialog::Project, window, cx),
                _ if self.state.read(cx).show_welcome => return,
                keys::NEW_CANVAS => self.new_canvas(window, cx),
                _ if self.state.read(cx).tabs.is_empty() => return,
                action if let Some(delta) = shortcut_delta(action) => {
                    let editor = &self.canvas.read(cx).editor;
                    if event.prefer_character_input
                        || self.menu.is_some()
                        || self.tab_menu.is_some()
                        || self.resizing
                        || self.panes.is_empty()
                        || !self.canvas_focus_handle(cx).is_focused(window)
                        || editor.is_editing()
                        || editor.menu.is_some()
                    {
                        return;
                    }
                    let handled = self.state.update(cx, |state, scx| {
                        let handled = move_selection(state, delta, |text, size| {
                            measure_text(window, text, size)
                        });
                        if handled {
                            scx.notify();
                        }
                        handled
                    });
                    if !handled {
                        return;
                    }
                    cx.stop_propagation();
                }
                keys::FIND => {
                    if self.menu.is_none() && self.tab_menu.is_none() {
                        window.dispatch_action(Box::new(actions::FindNodes), cx);
                    }
                }
                keys::CLOSE_TAB => self.request(
                    Action::Close(vec![self.state.read(cx).active_tab]),
                    window,
                    cx,
                ),
                keys::SAVE_ALL => self.save_all(window, cx),
                keys::SAVE_AS => self.pick_save_as(window, cx),
                keys::SAVE => self.save_current(window, cx),
                keys::COPY => {
                    let json = self.state.update(cx, |state, _| {
                        state
                            .copy_selection()
                            .and_then(|payload| payload.to_system_json().ok())
                    });
                    if let Some(json) = json {
                        GpuiClipboard::new(window, cx).write_text(json);
                    }
                }
                keys::CUT => {
                    let json = self.state.update(cx, |state, _| {
                        state
                            .cut_selection()
                            .and_then(|payload| payload.to_system_json().ok())
                    });
                    if let Some(json) = json {
                        GpuiClipboard::new(window, cx).write_text(json);
                    }
                }
                keys::PASTE => {
                    let clipboard = cx.read_from_clipboard();
                    let image = clipboard.as_ref().and_then(|item| {
                        item.entries().iter().find_map(|entry| match entry {
                            ClipboardEntry::Image(image) => Some(image.clone()),
                            _ => None,
                        })
                    });
                    let handled = image.is_some_and(|image| {
                        self.state
                            .update(cx, |state, _| state.paste_clipboard_image(&image))
                    });
                    if !handled {
                        let text = clipboard.and_then(|item| item.text());
                        self.state.update(cx, |state, _| {
                            if let Err(error) = state.paste_from_system(text) {
                                log::warn!(target: "graphite", "paste failed: {error}");
                            }
                        });
                    }
                }
                other => self.state.update(cx, |state, scx| {
                    state.run_action(other);
                    scx.notify();
                }),
            }
            cx.notify();
            return;
        }

        if chord.0.len() == 1 && self.keymap.has_longer_prefix(&chord, &context) {
            self.pending_chord = Some((combo, now));
        }
    }
}

fn shortcut_delta(action: &str) -> Option<Vector2D> {
    let (x, y) = match action {
        keys::MOVE_LEFT => (-20., 0.),
        keys::MOVE_RIGHT => (20., 0.),
        keys::MOVE_UP => (0., -20.),
        keys::MOVE_DOWN => (0., 20.),
        _ => return None,
    };
    Some(Vector2D::from_f64(x, y))
}

fn move_selection(
    state: &mut AppState,
    delta: Vector2D,
    measure: impl FnMut(&str, i32) -> (f64, f64),
) -> bool {
    if state.tool.is_dragging()
        || state.resize.is_some()
        || state.slider.is_some()
        || state.create_start.is_some()
        || state.wiring.active()
        || state.panning
        || !state.preview_transforms.is_empty()
    {
        return false;
    }
    match crate::mindmap::plan_shortcut_move(
        &state.engine,
        &state.selection,
        state.actor,
        delta,
        state.collision_options,
        || canvas_layout(state, measure),
        |id| crate::node_ui::read_only(&state.engine, id, state.plugins()),
    ) {
        ToolOutcome::Commands(commands) => state.commit_exact_commands(commands),
        ToolOutcome::Rejected { code, .. } => {
            state.edit_error = Some(crate::ui_error::UiError::local(code))
        }
        _ => return false,
    }
    state.drain_external_edits();
    true
}

fn shortcut_combo(keystroke: &gpui_kit::Keystroke) -> Option<KeyCombo> {
    use KeyCode::*;
    let key = match keystroke.key.as_str() {
        "a" | "A" => A,
        "b" | "B" => B,
        "c" | "C" => C,
        "d" | "D" => D,
        "e" | "E" => E,
        "f" | "F" => F,
        "g" | "G" => G,
        "h" | "H" => H,
        "i" | "I" => I,
        "j" | "J" => J,
        "k" | "K" => K,
        "l" | "L" => L,
        "m" | "M" => M,
        "n" | "N" => N,
        "o" | "O" => O,
        "p" | "P" => P,
        "q" | "Q" => Q,
        "r" | "R" => R,
        "s" | "S" => S,
        "t" | "T" => T,
        "u" | "U" => U,
        "v" | "V" => V,
        "w" | "W" => W,
        "x" | "X" => X,
        "y" | "Y" => Y,
        "z" | "Z" => Z,
        "0" => Digit0,
        "1" => Digit1,
        "2" => Digit2,
        "3" => Digit3,
        "4" => Digit4,
        "5" => Digit5,
        "6" => Digit6,
        "7" => Digit7,
        "8" => Digit8,
        "9" => Digit9,
        "enter" => Enter,
        "escape" => Escape,
        "space" => Space,
        "tab" => Tab,
        "backspace" => Backspace,
        "delete" => Delete,
        "up" | "arrowup" => ArrowUp,
        "down" | "arrowdown" => ArrowDown,
        "left" | "arrowleft" => ArrowLeft,
        "right" | "arrowright" => ArrowRight,
        "f1" => F1,
        "f2" => F2,
        "f3" => F3,
        "f4" => F4,
        "f5" => F5,
        "f6" => F6,
        "f7" => F7,
        "f8" => F8,
        "f9" => F9,
        "f10" => F10,
        "f11" => F11,
        "f12" => F12,
        _ => return None,
    };
    let mut bits = Modifiers::NONE;
    if keystroke.modifiers.control {
        bits = bits.union(Modifiers::CTRL);
    }
    if keystroke.modifiers.shift {
        bits = bits.union(Modifiers::SHIFT);
    }
    if keystroke.modifiers.alt {
        bits = bits.union(Modifiers::ALT);
    }
    if keystroke.modifiers.platform {
        bits = bits.union(Modifiers::SUPER);
    }
    Some(KeyCombo::new(bits, key))
}

#[cfg(test)]
mod tests;
