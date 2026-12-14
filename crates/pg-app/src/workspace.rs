//! Application workspace: four-region dock layout plus window chrome.

use crate::{
    actions,
    app_state::{AppState, CreateKind},
    canvas_view::CanvasPanel,
    clipboard_ui::SystemClipboard,
    panels::{
        console::ConsolePanel, inspector::InspectorPanel, outline::OutlinePanel,
        resources::ResourcesPanel,
    },
    shell,
};
use gpui_kit::{
    Context, Entity, Focusable, IntoElement, KeyDownEvent, Render, Window,
    component::dock::{DockArea, DockLayout, DockPlacement, DockSkin},
    div,
    prelude::*,
    px,
};
use std::time::{Duration, Instant};

use pg_shortcuts::{Chord, ContextId, KeyCode, KeyCombo, Keymap, contexts};

const CHORD_TIMEOUT: Duration = Duration::from_secs(1);

pub struct Workspace {
    area: Entity<DockArea>,
    canvas: Entity<CanvasPanel>,
    state: Entity<AppState>,
    keymap: Keymap,
    pending_chord: Option<(KeyCombo, Instant)>,
}

impl Workspace {
    /// The canvas focus handle, so the window can focus it on open.
    pub fn canvas_focus_handle(&self, cx: &gpui_kit::App) -> gpui_kit::FocusHandle {
        self.canvas.read(cx).focus_handle(cx)
    }

    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        keymap: Keymap,
        editor: &pg_config::EditorConfig,
    ) -> Self {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.configure_editor(editor);
            state
        });
        let (area, _skin) = DockSkin::dock_area("graphite-workspace", Some(1), window, cx);

        let canvas = cx.new(|cx| CanvasPanel::new(state.clone(), window, cx));
        let outline = cx.new(|cx| OutlinePanel::new(state.clone(), cx));
        let inspector = cx.new(|cx| InspectorPanel::new(state.clone(), window, cx));
        let console = cx.new(|cx| ConsolePanel::new(state.clone(), cx));
        let resources = cx.new(|cx| ResourcesPanel::new(state.clone(), cx));

        area.update(cx, |area, cx| {
            area.set_center(DockLayout::tabs().panel(canvas.clone()), window, cx);
            area.set_dock(
                DockPlacement::Left,
                DockLayout::tabs().panel(outline),
                window,
                cx,
            );
            area.set_dock(
                DockPlacement::Right,
                DockLayout::tabs().panel(inspector),
                window,
                cx,
            );
            area.set_dock(
                DockPlacement::Bottom,
                DockLayout::tabs().panel(console).panel(resources),
                window,
                cx,
            );
            area.set_dock_size(DockPlacement::Left, px(240.), window, cx);
            area.set_dock_size(DockPlacement::Right, px(280.), window, cx);
            area.set_dock_size(DockPlacement::Bottom, px(200.), window, cx);
            // Docks start open; hide all three so the canvas fills the window
            // and the toggle buttons reveal them on demand.
            area.toggle_dock(DockPlacement::Left, window, cx);
            area.toggle_dock(DockPlacement::Right, window, cx);
            area.toggle_dock(DockPlacement::Bottom, window, cx);
        });

        let recovery_store = state.read(cx).recovery_store();
        Self::prompt_recovery(window, cx, state.clone(), recovery_store.clone());
        crate::autosave::start_autosave(
            window,
            cx,
            state.clone(),
            recovery_store,
            std::time::Duration::from_secs(editor.autosave_interval_secs),
            editor.autosave_enabled,
        );

        // Track OS light/dark changes for the whole session. Prefer the
        // window's cached appearance, which is reliable on Linux too.
        cx.observe_window_appearance(window, |_, window, cx| {
            crate::theme::apply_system_appearance(window.appearance(), cx);
            cx.notify();
        })
        .detach();

        Self {
            area,
            canvas,
            state,
            keymap,
            pending_chord: None,
        }
    }

    /// Ask whether to restore the newest crash-recovery snapshot, if any.
    fn prompt_recovery(
        window: &mut Window,
        cx: &mut Context<Self>,
        state: Entity<AppState>,
        store: pg_storage::AutosaveStore,
    ) {
        let candidates = match store.list_recovery() {
            Ok(candidates) => candidates,
            Err(error) => {
                log::warn!(target: "graphite", "failed to scan recovery snapshots: {error}");
                return;
            }
        };
        let Some(newest) = candidates.into_iter().max_by_key(|entry| entry.saved_at) else {
            return;
        };
        let ui = crate::i18n::ui();
        let answer = window.prompt(
            gpui_kit::PromptLevel::Info,
            ui.recover_title,
            Some(ui.recover_detail),
            &[ui.recover_yes, ui.recover_no],
            cx,
        );
        cx.spawn(async move |_this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let recovered = store.load_recovery(newest.project, newest.canvas);
            let Ok(document) = recovered else {
                log::warn!(target: "graphite", "recovery snapshot could not be loaded");
                return;
            };
            cx.update(|cx| {
                state.update(cx, |s, cx| {
                    match s.restore_recovery(newest.project, document) {
                        Ok(()) => cx.notify(),
                        Err(error) => {
                            log::warn!(target: "graphite", "failed to restore canvas: {error}")
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn dispatch_shortcut(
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
                pg_shortcuts::actions::COPY => {
                    let json = self.state.update(cx, |state, _| {
                        state
                            .copy_selection()
                            .and_then(|payload| payload.to_system_json().ok())
                    });
                    if let Some(json) = json {
                        crate::clipboard_ui::GpuiClipboard::new(window, cx).write_text(json);
                    }
                }
                pg_shortcuts::actions::CUT => {
                    let json = self.state.update(cx, |state, _| {
                        state
                            .cut_selection()
                            .and_then(|payload| payload.to_system_json().ok())
                    });
                    if let Some(json) = json {
                        crate::clipboard_ui::GpuiClipboard::new(window, cx).write_text(json);
                    }
                }
                pg_shortcuts::actions::PASTE => {
                    let text = crate::clipboard_ui::GpuiClipboard::new(window, cx).read_text();
                    self.state.update(cx, |state, _| {
                        if let Err(error) = state.paste_from_system(text) {
                            log::warn!(target: "graphite", "paste failed: {error}");
                        }
                    });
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

    pub(crate) fn toggle_dock(
        &self,
        placement: DockPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let area = self.area.clone();
        area.update(cx, |area, cx| area.toggle_dock(placement, window, cx));
        cx.notify();
    }

    fn set_create_kind(&self, kind: CreateKind, cx: &mut Context<Self>) {
        self.state.update(cx, |state, ctx| {
            state.set_create_kind(kind);
            ctx.notify();
        });
        cx.notify();
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.clone();
        let area = self.area.clone();
        let this = cx.entity();
        let show_welcome = state.read(cx).show_welcome;

        div()
            .size_full()
            .relative()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let welcome = this.state.read(cx).show_welcome;
                if welcome {
                    if event.keystroke.key == "escape" {
                        this.state.update(cx, |state, _| state.close_welcome());
                        cx.notify();
                    }
                    return;
                }
                this.dispatch_shortcut(event, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &actions::ToggleLeftDock, window, cx| {
                    this.toggle_dock(DockPlacement::Left, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::ToggleRightDock, window, cx| {
                    this.toggle_dock(DockPlacement::Right, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::ToggleBottomDock, window, cx| {
                    this.toggle_dock(DockPlacement::Bottom, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &actions::ToggleGrid, _, cx| {
                this.state.update(cx, |state, _| {
                    state.grid_visible = !state.grid_visible;
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SetToolSelect, _, cx| {
                this.state.update(cx, |state, _| {
                    state.set_tool(pg_interaction::ToolKind::Select);
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SetToolHand, _, cx| {
                this.state.update(cx, |state, _| {
                    state.set_tool(pg_interaction::ToolKind::Hand);
                });
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &actions::CreateStoryboard, window, cx| {
                    let p = window.mouse_position();
                    this.state.update(cx, |s, ctx| {
                        crate::node_ui::storyboard_at_pointer(s, p.x.as_f32(), p.y.as_f32());
                        ctx.notify();
                    });
                }),
            )
            .on_action(cx.listener(|this, _: &actions::CreateRect, _, cx| {
                this.set_create_kind(CreateKind::Rect, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CreateEllipse, _, cx| {
                this.set_create_kind(CreateKind::Ellipse, cx);
            }))
            .on_action(
                cx.listener(|this, action: &actions::CreateNode, window, cx| {
                    let kind = pg_model::KindId::from_u128(action.kind);
                    let p = window.mouse_position();
                    this.state.update(cx, |s, ctx| {
                        let local = s.canvas_point(p.x.as_f32(), p.y.as_f32());
                        let center = if s.viewport.0 > 0. && s.viewport.1 > 0. {
                            let viewport = pg_model::Rect::new(
                                pg_model::Point2D::ORIGIN,
                                pg_model::Size2D::from_f64(
                                    s.viewport.0 as f64,
                                    s.viewport.1 as f64,
                                ),
                            );
                            if viewport.contains(local) {
                                s.screen_to_world(p.x.as_f32(), p.y.as_f32())
                            } else {
                                s.camera.center
                            }
                        } else {
                            s.camera.center
                        };
                        let id = s.create_kind_at(kind, center);
                        if s.document.nodes().contains(id) {
                            s.selection.select(id);
                        }
                        ctx.notify();
                    });
                }),
            )
            .on_action(cx.listener(|this, _: &actions::CreateVideo, _, cx| {
                this.set_create_kind(CreateKind::Video, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CreateAudio, _, cx| {
                this.set_create_kind(CreateKind::Audio, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SaveDocument, _, cx| {
                this.state.update(cx, |state, _| state.save());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::FitView, _, cx| {
                this.state.update(cx, |state, _| state.fit_to_content());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::NewProject, _, cx| {
                this.state.update(cx, |state, _| {
                    if let Err(error) = state.create_project(crate::i18n::ui().new_project) {
                        log::warn!(target: "graphite", "create project failed: {error}");
                    }
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::OpenProject, _, cx| {
                let id = this.state.read(cx).recent_projects().first().map(|p| p.id);
                if let Some(id) = id {
                    this.state.update(cx, |state, _| {
                        if let Err(error) = state.open_project(id) {
                            log::warn!(target: "graphite", "open project failed: {error}");
                        }
                    });
                    cx.notify();
                }
            }))
            .child(div().absolute().inset_0().child(area))
            .child(shell::floating_top_bar(&state, &this, window, cx))
            .child(shell::floating_status_bar(&state, &this, cx))
            .child(crate::minimap::floating_minimap(&state, window, cx))
            .when(show_welcome, |this| {
                this.child(
                    div()
                        .id("welcome-overlay")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .child(crate::welcome::WelcomePage::new(state.clone())),
                )
            })
    }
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
        "arrowup" => ArrowUp,
        "arrowdown" => ArrowDown,
        "arrowleft" => ArrowLeft,
        "arrowright" => ArrowRight,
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
    let mut bits = pg_shortcuts::Modifiers::NONE;
    if keystroke.modifiers.control {
        bits = bits.union(pg_shortcuts::Modifiers::CTRL);
    }
    if keystroke.modifiers.shift {
        bits = bits.union(pg_shortcuts::Modifiers::SHIFT);
    }
    if keystroke.modifiers.alt {
        bits = bits.union(pg_shortcuts::Modifiers::ALT);
    }
    if keystroke.modifiers.platform {
        bits = bits.union(pg_shortcuts::Modifiers::SUPER);
    }
    Some(KeyCombo::new(bits, key))
}
