//! Canvas panel: renders the document's render tree and handles pointer
//! interaction. The canvas reads and mutates shared [`AppState`] rather than
//! owning document state itself.

mod paint;
pub(crate) use paint::label;
use paint::paint_canvas;
use std::{sync::Arc, time::Instant};

use crate::{
    actions,
    app_state::AppState,
    clipboard_ui::{GpuiClipboard, SystemClipboard},
};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, KeyUpEvent,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, ScrollEvent,
    SharedString, Subscription, TextRun, Window, canvas,
    component::{
        Icon, IconName, Sizable,
        dock::{BasePanel, Panel, PanelEvent},
        h_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_interaction::{
    ToolOutcome,
    wires::{Preview, WireLayout},
};
use pg_model::{Camera, Document, NodeId, PluginRegistry};

/// Longest stretch of panning credited to a single frame, so a stalled frame
/// never turns into one large jump.
const MAX_FRAME_SECONDS: f64 = 0.05;

/// Text metrics used for auto-sizing nodes (matches the built-in text plugin).
const DEFAULT_TEXT_SIZE: i32 = 18;
pub(crate) const TEXT_PADDING: f64 = 10.0;
const MIN_NODE_SIZE: (f64, f64) = (40.0, 28.0);

/// The canvas owns focus and transient editor widgets. Document edits go through AppState.
pub struct CanvasPanel {
    empty_click: crate::creation::EmptyClick,
    pub(crate) editor: crate::node_ui::Editor,
    state: gpui_kit::Entity<AppState>,
    focus_handle: FocusHandle,
    /// Dropping this would stop the blur listener that releases held pan keys.
    _blur_subscription: Subscription,
    /// Cached measured text extents for auto-sized nodes: (text, font px) -> (w, h).
    text_metrics: std::collections::BTreeMap<(String, i32), (f64, f64)>,
    /// Cached derived layout, reused while the document and live previews are
    /// unchanged. Avoids cloning the whole document and re-routing every wire
    /// on frames where only the camera or selection changed.
    derived: Option<DerivedLayout>,
}

struct DerivedLayout {
    key: (u64, Vec<(pg_model::NodeId, pg_model::Transform2D)>),
    layout: Arc<Document>,
    wires: Arc<pg_interaction::wires::WireLayout>,
}

fn preview_fingerprint(state: &AppState) -> Vec<(pg_model::NodeId, pg_model::Transform2D)> {
    state
        .preview_transforms
        .iter()
        .map(|(&id, &t)| (id, t))
        .collect()
}

impl CanvasPanel {
    pub fn new(
        state: gpui_kit::Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let focus_handle = cx.focus_handle();
        // A key released after the canvas lost focus or the window went
        // inactive is never delivered, so drop the held pan keys on blur
        // instead of panning forever.
        let _blur_subscription = cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.editor.menu = None;
            this.empty_click.clear();
            this.state.update(cx, |state, _| {
                state.pan_keys.clear();
                state.cancel_drag();
            });
        });
        Self {
            empty_click: Default::default(),
            editor: crate::node_ui::Editor::new(state.clone(), focus_handle.clone(), window, cx),
            state,
            focus_handle,
            _blur_subscription,
            text_metrics: std::collections::BTreeMap::new(),
            derived: None,
        }
    }

    fn screen_point(event: &MouseMoveEvent) -> (f32, f32) {
        (event.position.x.as_f32(), event.position.y.as_f32())
    }

    fn apply_outcome(outcome: ToolOutcome, state: &mut AppState) {
        match outcome {
            ToolOutcome::Commands(commands) => {
                state.commit_commands(commands);
            }
            ToolOutcome::PreviewTransform(transforms) => {
                state.preview_transforms = transforms.into_iter().collect();
            }
            ToolOutcome::CameraPan(delta) => state.camera.pan_by_screen_delta(delta),
            ToolOutcome::SelectionChanged | ToolOutcome::None => {}
        }
        state.drain_external_edits();
    }

    /// Feed a key press or release into keyboard panning.
    fn set_pan_key(
        &mut self,
        keystroke: &Keystroke,
        pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Modified keys keep their normal meaning; only bare W/A/S/D pan.
        if keystroke.modifiers.modified() {
            return;
        }
        let is_pan_key = self
            .state
            .update(cx, |state, _| state.pan_keys.set(&keystroke.key, pressed));
        if pressed && is_pan_key {
            self.start_pan_loop(window, cx);
        }
    }

    /// Start the frame-by-frame pan loop unless it is already running.
    fn start_pan_loop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let already_running = self.state.update(cx, |state, _| {
            let already_running = state.pan_loop_active;
            state.pan_loop_active = true;
            already_running
        });
        if already_running {
            return;
        }
        let state = self.state.clone();
        let panel = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            Self::pan_frame(state, panel, Instant::now(), window, cx);
        });
    }

    /// Pan by one frame's worth, then keep looping while a pan key is held.
    fn pan_frame(
        state: gpui_kit::Entity<AppState>,
        panel: gpui_kit::WeakEntity<Self>,
        since: Instant,
        window: &mut Window,
        cx: &mut App,
    ) {
        let now = Instant::now();
        let seconds = now
            .duration_since(since)
            .as_secs_f64()
            .min(MAX_FRAME_SECONDS);
        let held = state.update(cx, |state, _| {
            let delta = state.pan_keys.delta(seconds);
            state.camera.pan_by_screen_delta(delta);
            !state.pan_keys.is_idle()
        });
        let still_panning = held && panel.update(cx, |_, cx| cx.notify()).is_ok();
        if !still_panning {
            state.update(cx, |state, _| state.pan_loop_active = false);
            return;
        }
        window.on_next_frame(move |window, cx| {
            Self::pan_frame(state, panel, now, window, cx);
        });
    }
}

/// Immutable paint-time snapshot of the shared [`AppState`], prepared in
/// `render` and handed to the canvas paint closure.
pub(crate) struct CanvasSnapshot {
    creation: Option<(pg_model::Rect, pg_model::RenderDescriptor)>,
    pub(crate) camera: Camera,
    pub(crate) plugins: Arc<PluginRegistry>,
    pub(crate) document: Arc<Document>,
    pub(crate) selected: std::collections::BTreeSet<NodeId>,
    pub(crate) wires: Arc<WireLayout>,
    pub(crate) wire_preview: Preview,
    pub(crate) edge: Option<pg_model::EdgeId>,
    pub(crate) wire_hint: Option<String>,
    pub(crate) cursor: pg_model::Point2D,
    pub(crate) grid_visible: bool,
    pub(crate) slider: Option<crate::node_ui::SliderDrag>,
    pub(crate) handles: Option<crate::resize::Handles>,
    pub(crate) card_menu: Option<(NodeId, &'static str)>,
}

impl BasePanel for CanvasPanel {
    fn panel_name(&self) -> &'static str {
        "canvas"
    }
}

impl Panel for CanvasPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_1()
            .child(Icon::new(IconName::Square).small())
            .child(crate::i18n::ui().canvas)
    }
}

impl EventEmitter<PanelEvent> for CanvasPanel {}

impl Focusable for CanvasPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

pub(crate) fn measure_text(window: &Window, text: &str) -> (f64, f64) {
    let font_size = px(DEFAULT_TEXT_SIZE as f32);
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: gpui_kit::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        font_size,
        &[run],
        None,
    );
    (line.width().as_f32() as f64, font_size.as_f32() as f64)
}

pub(crate) fn auto_size(
    doc: &Document,
    id: NodeId,
    node: &pg_model::Node,
    measure: &mut impl FnMut(&str) -> (f64, f64),
) -> pg_model::Size2D {
    if let Some(spec) = crate::node_ui::panel(node.kind) {
        return node
            .port_layout_size(spec.size(node.flags.contains(pg_model::NodeFlags::COLLAPSED)));
    }
    let mut text = doc.text_of(id);
    if text.is_empty() {
        if let Some(pg_model::AttrValue::Str(label)) = node.attributes.get("label") {
            text.clone_from(label);
        } else if node.kind == pg_model::KindId::from_u128(3) {
            text = crate::i18n::ui().text.into();
        }
    }
    let (w, h) = text
        .split('\n')
        .map(measure)
        .fold((0_f64, 0_f64), |(width, height), (w, h)| {
            (width.max(w), height + h)
        });
    node.port_layout_size(pg_model::Size2D::from_f64(
        (w + 2. * TEXT_PADDING).max(MIN_NODE_SIZE.0),
        (h * 1.2 + 2. * TEXT_PADDING).max(MIN_NODE_SIZE.1),
    ))
}

pub(crate) fn canvas_layout(
    state: &AppState,
    mut measure: impl FnMut(&str) -> (f64, f64),
) -> Document {
    let mut layout = state.document.clone();
    for (key, node) in state.document.nodes().iter() {
        let id = NodeId::from_u128(*key);
        let mut t = state
            .preview_transforms
            .get(&id)
            .copied()
            .unwrap_or(node.transform);
        if !state.preview_transforms.contains_key(&id)
            || state.resize.as_ref().is_none_or(|drag| drag.id != id)
        {
            t.size = match node.size_adjust {
                pg_model::SizeAdjust::Auto => auto_size(&state.document, id, node, &mut measure),
                pg_model::SizeAdjust::Manual => crate::node_ui::size_for(node)
                    .unwrap_or_else(|| crate::node_ui::manual_size(node, t.size)),
            };
        }
        if t != node.transform {
            layout.preview_transform(id, t);
        }
    }
    layout
}

impl Render for CanvasPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let key = (state.document.change_count(), preview_fingerprint(state));
        let (layout, wires) = if self
            .derived
            .as_ref()
            .is_some_and(|cached| cached.key == key)
        {
            let cached = self.derived.as_ref().expect("cached layout");
            (Arc::clone(&cached.layout), Arc::clone(&cached.wires))
        } else {
            let layout = Arc::new(canvas_layout(state, |text| {
                *self
                    .text_metrics
                    .entry((text.to_owned(), DEFAULT_TEXT_SIZE))
                    .or_insert_with(|| measure_text(window, text))
            }));
            let wires = Arc::new(WireLayout::new(&layout, state.camera.scale));
            self.derived = Some(DerivedLayout {
                key,
                layout: Arc::clone(&layout),
                wires: Arc::clone(&wires),
            });
            (layout, wires)
        };
        let handles = crate::resize::Handles::new(state, &layout);
        let mouse = window.mouse_position();
        let hovered =
            handles.and_then(|h| h.hit(state.screen_to_world(mouse.x.as_f32(), mouse.y.as_f32())));
        let cursor = state
            .resize
            .as_ref()
            .map(|drag| drag.handle)
            .or(hovered)
            .map(crate::resize::cursor);
        let slice_start = Arc::clone(&layout);
        let slice_move = Arc::clone(&layout);
        let slice_end = Arc::clone(&layout);
        let slice_wires = Arc::clone(&wires);
        let slice_release = Arc::clone(&wires);
        let moving = Arc::clone(&wires);
        let releasing = Arc::clone(&wires);
        let editor = self.editor.overlay(&layout, cx);
        let snapshot = CanvasSnapshot {
            creation: crate::creation::preview(state),
            handles,
            slider: state.slider,
            card_menu: self.editor.menu,
            wires: Arc::clone(&wires),
            edge: state.wiring.selected,
            wire_preview: state.wiring.preview(&wires),
            wire_hint: self
                .editor
                .error
                .clone()
                .or_else(|| {
                    state
                        .wiring
                        .hint
                        .map(|hint| crate::i18n::ui().hint(hint).to_owned())
                })
                .or_else(|| {
                    state
                        .edit_error
                        .as_ref()
                        .map(|error| format!("{} · {error}", crate::i18n::ui().invalid))
                }),
            cursor: pg_model::Point2D::from_f64(state.cursor_world.0, state.cursor_world.1),
            camera: state.camera.clone(),
            plugins: Arc::clone(&state.plugins),
            document: Arc::clone(&layout),
            selected: state.selection.ids().collect(),
            grid_visible: state.grid_visible,
        };
        let focus_handle = self.focus_handle.clone();

        let surface = div()
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&focus_handle)
            .key_context("canvas")
            .when(
                state.wiring.slicing() || state.create_kind != crate::app_state::CreateKind::None,
                |surface| surface.cursor(gpui_kit::CursorStyle::Crosshair),
            )
            .when_some(
                cursor.filter(|_| !state.wiring.slicing()),
                |surface, cursor| surface.cursor(cursor),
            )
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui_kit::ModifiersChangedEvent, window, cx| {
                    if this.state.read(cx).resize.is_some() {
                        let p = window.mouse_position();
                        this.state.update(cx, |s, _| {
                            s.update_resize(
                                s.screen_to_world(p.x.as_f32(), p.y.as_f32()),
                                event.modifiers.shift,
                                event.modifiers.alt,
                            );
                        });
                        cx.notify();
                    }
                },
            ))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.editor.menu = None;
                    this.editor.error = None;
                    this.empty_click.clear();
                    this.state.update(cx, |state, _| state.cancel_drag());
                    cx.notify();
                }
                this.set_pan_key(&event.keystroke, true, window, cx);
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, window, cx| {
                this.set_pan_key(&event.keystroke, false, window, cx);
            }))
            // Global shortcuts are handled once by the workspace root; this
            // view only owns canvas-context actions.
            .on_action(cx.listener(|this, _: &actions::CopySelection, window, cx| {
                let json = this.state.update(cx, |state, _| {
                    state
                        .copy_selection()
                        .and_then(|payload| payload.to_system_json().ok())
                });
                if let Some(json) = json {
                    GpuiClipboard::new(window, cx).write_text(json);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::CutSelection, window, cx| {
                let json = this.state.update(cx, |state, _| {
                    state
                        .cut_selection()
                        .and_then(|payload| payload.to_system_json().ok())
                });
                if let Some(json) = json {
                    GpuiClipboard::new(window, cx).write_text(json);
                }
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &actions::PasteClipboard, window, cx| {
                    let text = GpuiClipboard::new(window, cx).read_text();
                    this.state.update(cx, |state, _| {
                        if let Err(error) = state.paste_from_system(text) {
                            log::warn!(target: "graphite", "paste failed: {error}");
                        }
                    });
                    cx.notify();
                }),
            )
            .on_action(cx.listener(|this, _: &actions::DeleteSelection, _, cx| {
                this.state.update(cx, |state, _| {
                    state.run_action(pg_interaction::action_names::DELETE)
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SelectAll, _, cx| {
                this.state.update(cx, |state, _| {
                    state.run_action(pg_interaction::action_names::SELECT_ALL)
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ZoomIn, _, cx| {
                this.state.update(cx, |state, _| state.zoom(1.25));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ZoomOut, _, cx| {
                this.state.update(cx, |state, _| state.zoom(0.8));
                cx.notify();
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let pos = (event.position.x.as_f32(), event.position.y.as_f32());
                if this
                    .state
                    .update(cx, |state, _| state.scroll_zoom(event.delta, pos))
                {
                    this.empty_click.clear();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.empty_click.clear();
                    let started = this.state.update(cx, |s, _| {
                        let at =
                            s.screen_to_world(event.position.x.as_f32(), event.position.y.as_f32());
                        handles.is_none_or(|h| h.hit(at).is_none())
                            && s.begin_slice(&slice_start, &slice_wires, at)
                    });
                    if started {
                        this.editor.menu = None;
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseUpEvent, _, cx| {
                    if this.state.read(cx).wiring.slicing() {
                        this.state.update(cx, |s, _| {
                            let at = s.screen_to_world(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                            );
                            s.finish_slice(&slice_end, &slice_release, at);
                        });
                        App::notify(cx, this.state.entity_id());
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, _| {
                        if s.wiring.slicing() {
                            s.wiring.cancel();
                        }
                    });
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.state.read(cx).wiring.slicing() {
                        return;
                    }
                    this.focus_handle.focus(window, cx);
                    let shift = event.modifiers.shift;
                    this.state.update(cx, |state, _| state.edit_error = None);
                    let position = (event.position.x.as_f32(), event.position.y.as_f32());
                    if let Some(handles) = handles {
                        let at = this.state.read(cx).screen_to_world(position.0, position.1);
                        if let Some(handle) = handles.hit(at) {
                            this.editor.menu = None;
                            this.empty_click.clear();
                            this.state
                                .update(cx, |s, _| s.begin_resize(&layout, handles.id, handle, at));
                            cx.notify();
                            return;
                        }
                    }
                    let over_port = wires
                        .port_at(
                            this.state.read(cx).screen_to_world(position.0, position.1),
                            false,
                        )
                        .is_some();
                    if !event.modifiers.alt
                        && !over_port
                        && this.editor.press(&layout, position, window, cx)
                    {
                        this.empty_click.clear();
                        return;
                    }
                    this.state.update(cx, |state, _| {
                        let world = state.screen_to_world(position.0, position.1);
                        if state.create_kind != crate::app_state::CreateKind::None {
                            this.empty_click.clear();
                            state.begin_create(world, event.click_count);
                            return;
                        }
                        if state.wire_press(&layout, &wires, world, event.modifiers.alt, shift) {
                            this.empty_click.clear();
                            return;
                        }
                        if state.tool.tool() == pg_interaction::ToolKind::Select
                            && !event.modifiers.modified()
                            && pg_interaction::tool::hit_test(&layout, world).is_none()
                        {
                            if this.empty_click.press(
                                state.document.id,
                                state.canvas_point(position.0, position.1),
                                event.click_count,
                                Instant::now(),
                            ) {
                                state.cancel_drag();
                                state.create_default_shape_at(world);
                                return;
                            }
                        } else {
                            this.empty_click.clear();
                        }
                        let outcome =
                            state
                                .tool
                                .pointer_down(&layout, &mut state.selection, world, shift);
                        Self::apply_outcome(outcome, state);
                    });
                    App::notify(cx, this.state.entity_id());
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let point = (event.position.x.as_f32(), event.position.y.as_f32());
                    this.state.update(cx, |state, _| {
                        this.empty_click.clear();
                        if state.wiring.slicing() {
                            state.wiring.cancel();
                        }
                        state.panning = true;
                        state.last_screen = Some(point);
                    });
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let current = Self::screen_point(event);
                this.state.update(cx, |state, _| {
                    this.empty_click
                        .moved(state.canvas_point(current.0, current.1));
                    if state.panning {
                        if let Some(last) = state.last_screen {
                            let dx = current.0 - last.0;
                            let dy = current.1 - last.1;
                            state
                                .camera
                                .pan_by_screen_delta(pg_model::Vector2D::from_f64(
                                    dx as f64, dy as f64,
                                ));
                        }
                        state.last_screen = Some(current);
                    }
                    let world = state.screen_to_world(current.0, current.1);
                    state.cursor_world = (world.x.to_f64(), world.y.to_f64());
                    if state.wiring.slicing() {
                        if event.pressed_button == Some(MouseButton::Right) {
                            state.wiring.update(&slice_move, &moving, world);
                        } else {
                            state.wiring.cancel();
                        }
                        return;
                    }
                    if state.create_start.is_some() {
                        if event.pressed_button != Some(MouseButton::Left) {
                            state.cancel_drag();
                        }
                        return;
                    }
                    if state.resize.is_some() {
                        if event.pressed_button == Some(MouseButton::Left) {
                            state.update_resize(world, event.modifiers.shift, event.modifiers.alt);
                        } else {
                            state.cancel_drag();
                        }
                        return;
                    }
                    if state.move_slider(world) {
                        return;
                    }
                    if state.wiring.active() {
                        state.wiring.update(&state.document, &moving, world);
                        return;
                    }
                    let outcome = state.tool.pointer_move(world);
                    Self::apply_outcome(outcome, state);
                });
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, _| {
                        state.panning = false;
                        state.last_screen = None;
                        state.cancel_drag();
                    });
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseUpEvent, _, cx| {
                    let position = (event.position.x.as_f32(), event.position.y.as_f32());
                    this.state.update(cx, |state, _| {
                        let world = state.screen_to_world(position.0, position.1);
                        if state.wiring.slicing() {
                            return;
                        }
                        if state.resize.is_some() {
                            state.finish_resize(world, event.modifiers.shift, event.modifiers.alt);
                            return;
                        }
                        if state.release_slider(world) {
                            return;
                        }
                        if state.wiring.active() {
                            let commands = state.wiring.release(&state.document, &releasing, world);
                            state.submit_wires(commands);
                            return;
                        }
                        if state.create_start.is_some() {
                            state.finish_create_drag(world);
                            return;
                        }
                        let mut sequence = 0u64;
                        let outcome = state.tool.pointer_up(
                            &state.document,
                            &mut state.selection,
                            world,
                            state.actor,
                            pg_model::TransactionId::new(),
                            &mut sequence,
                        );
                        Self::apply_outcome(outcome, state);

                        state.preview_transforms.clear();
                    });
                    App::notify(cx, this.state.entity_id());
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, _| {
                        if state.tool.is_dragging()
                            || state.resize.is_some()
                            || state.slider.is_some()
                            || state.wiring.active()
                            || state.create_start.is_some()
                        {
                            state.cancel_drag();
                        }
                    });
                    cx.notify();
                }),
            )
            .child({
                let viewport_state = self.state.clone();
                canvas(
                    move |bounds, _window, cx| {
                        let (width, height) =
                            (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                        let (origin_x, origin_y) =
                            (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
                        // Keep the shared viewport in step with the real panel
                        // size so coordinate math never uses the stale default.
                        viewport_state.update(cx, |state, _| {
                            state.set_viewport(width, height);
                            state.set_canvas_origin(origin_x, origin_y);
                        });
                        snapshot
                    },
                    move |bounds, snapshot, window, cx| {
                        paint_canvas(bounds, &snapshot, window, cx);
                    },
                )
                .size_full()
            });
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(surface)
            .children(editor)
    }
}
