//! Canvas panel: renders the document's render tree and handles pointer
//! interaction. The canvas reads and mutates shared [`AppState`] rather than
//! owning document state itself.

use std::{sync::Arc, time::Instant};

use crate::{
    actions,
    app_state::AppState,
    clipboard_ui::{GpuiClipboard, SystemClipboard},
};
use gpui_kit::{
    App, Bounds, Context, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement, KeyDownEvent,
    KeyUpEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder,
    Pixels, Render, ScrollDelta, ScrollEvent, SharedString, Subscription, TextAlign, TextRun,
    Window, canvas,
    component::{
        ActiveTheme, Icon, IconName, Sizable,
        dock::{BasePanel, Panel, PanelEvent},
        h_flex,
    },
    div, fill, point,
    prelude::*,
    px, size,
};
use pg_interaction::ToolOutcome;
use pg_model::{Camera, Document, NodeId, PluginRegistry, Rect, Transform2D};

/// Longest stretch of panning credited to a single frame, so a stalled frame
/// never turns into one large jump.
const MAX_FRAME_SECONDS: f64 = 0.05;

/// Text metrics used for auto-sizing nodes (matches the built-in text plugin).
const DEFAULT_TEXT_SIZE: i32 = 18;
const TEXT_PADDING: f64 = 10.0;
const MIN_NODE_SIZE: (f64, f64) = (40.0, 28.0);

/// The dockable canvas. Owns only its focus handle; all document state lives
/// in [`AppState`].
pub struct CanvasPanel {
    state: gpui_kit::Entity<AppState>,
    focus_handle: FocusHandle,
    /// Dropping this would stop the blur listener that releases held pan keys.
    _blur_subscription: Subscription,
    /// Cached measured text extents for auto-sized nodes: (text, font px) -> (w, h).
    text_metrics: std::collections::BTreeMap<(String, i32), (f64, f64)>,
}

impl CanvasPanel {
    pub fn new(
        state: gpui_kit::Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        // A key released after the canvas lost focus or the window went
        // inactive is never delivered, so drop the held pan keys on blur
        // instead of panning forever.
        let _blur_subscription = cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.state.update(cx, |state, _| state.pan_keys.clear());
        });
        Self {
            state,
            focus_handle,
            _blur_subscription,
            text_metrics: std::collections::BTreeMap::new(),
        }
    }

    fn screen_point(event: &MouseMoveEvent) -> (f32, f32) {
        (event.position.x.as_f32(), event.position.y.as_f32())
    }

    fn apply_outcome(outcome: ToolOutcome, state: &mut AppState) {
        match outcome {
            ToolOutcome::Commands(commands) => {
                state.commit_commands(commands);
                state.preview_transforms.clear();
            }
            ToolOutcome::PreviewTransform(transforms) => {
                // Keep the drag preview collision-free: a dragged node pushes
                // overlapping neighbours out of the way (live, no history).
                let mut previews: std::collections::BTreeMap<NodeId, Transform2D> =
                    transforms.into_iter().collect();
                let mut rounds = 0;
                loop {
                    if rounds >= 4 {
                        break;
                    }
                    rounds += 1;
                    let mut pushes: Vec<(NodeId, Transform2D)> = Vec::new();
                    for (id, transform) in previews.iter() {
                        let bounds = Rect::new(transform.position, transform.size);
                        for (other, delta) in state.document.colliding_neighbors(*id, bounds) {
                            let base = previews
                                .get(&other)
                                .copied()
                                .or_else(|| state.document.nodes().get(other).map(|n| n.transform))
                                .unwrap_or(*transform);
                            pushes.push((
                                other,
                                Transform2D {
                                    position: base.position.translate(delta),
                                    ..base
                                },
                            ));
                        }
                    }
                    if pushes.is_empty() {
                        break;
                    }
                    let mut changed = false;
                    for (id, transform) in pushes {
                        if previews.get(&id) != Some(&transform) {
                            previews.insert(id, transform);
                            changed = true;
                        }
                    }
                    if !changed {
                        break;
                    }
                }
                state.preview_transforms = previews;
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
    pub(crate) camera: Camera,
    pub(crate) plugins: Arc<PluginRegistry>,
    pub(crate) document: Document,
    pub(crate) selected: Vec<NodeId>,
    pub(crate) grid_visible: bool,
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
            .child("Canvas")
    }
}

impl EventEmitter<PanelEvent> for CanvasPanel {}

impl Focusable for CanvasPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CanvasPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let mut snapshot_document = state.document.clone();
        // Overlay live drag positions onto the render-only copy so nodes track
        // the cursor without polluting the committed document / history.
        for (id, transform) in &state.preview_transforms {
            snapshot_document.preview_transform(*id, *transform);
        }

        // Auto-sized nodes: measure their text (canonical CRDT text projected
        // to "label" by the model) and fit the render size to the content.
        // Render-only overlay keeps history clean and is recomputed each frame.
        let text_style = window.text_style();
        let font = text_style.font();
        let nodes: Vec<(NodeId, pg_model::SizeAdjust)> = snapshot_document
            .nodes()
            .iter()
            .map(|(key, node)| (NodeId::from_u128(*key), node.size_adjust))
            .collect();
        for (id, size_adjust) in nodes {
            if size_adjust != pg_model::SizeAdjust::Auto {
                continue;
            }
            let text = snapshot_document.text_of(id);
            let key = (text.clone(), DEFAULT_TEXT_SIZE);
            let (w, h) = if let Some(metrics) = self.text_metrics.get(&key) {
                *metrics
            } else {
                let font_size = px(DEFAULT_TEXT_SIZE as f32);
                let run = TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: gpui_kit::hsla(0.0, 0.0, 0.0, 1.0),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    SharedString::from(text.clone()),
                    font_size,
                    &[run],
                    None,
                );
                let metrics = (line.width().as_f32() as f64, font_size.as_f32() as f64);
                self.text_metrics.insert(key.clone(), metrics);
                metrics
            };
            // Fit to the longest line; no width-based wrapping, matching how
            // the text is actually painted. Keep a minimum footprint.
            let new_w = (w + 2.0 * TEXT_PADDING).max(MIN_NODE_SIZE.0);
            let new_h = (h * 1.2 + 2.0 * TEXT_PADDING).max(MIN_NODE_SIZE.1);
            if let Some(node) = snapshot_document.nodes().get(id) {
                let transform = Transform2D {
                    size: pg_model::Size2D::from_f64(new_w, new_h),
                    position: node.transform.position,
                    ..node.transform
                };
                snapshot_document.preview_transform(id, transform);
            }
        }
        let snapshot = CanvasSnapshot {
            camera: state.camera.clone(),
            plugins: Arc::clone(&state.plugins),
            document: snapshot_document,
            selected: state.selection.ids().collect(),
            grid_visible: state.grid_visible,
        };
        let focus_handle = self.focus_handle.clone();

        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&focus_handle)
            .key_context("canvas")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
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
                let delta = match event.delta {
                    ScrollDelta::Lines(delta) => delta.y,
                    ScrollDelta::Pixels(delta) => delta.y.as_f32() / 16.0,
                };
                if delta != 0.0 {
                    let factor = if delta > 0.0 { 0.9 } else { 1.1 };
                    let pointer = (event.position.x.as_f32(), event.position.y.as_f32());
                    this.state.update(cx, |state, _| {
                        state.camera.zoom_at_screen(
                            pg_model::Point2D::from_f64(pointer.0 as f64, pointer.1 as f64),
                            pg_model::Fixed::from_f64(factor),
                            pg_model::Size2D::from_f64(
                                state.viewport.0 as f64,
                                state.viewport.1 as f64,
                            ),
                        );
                    });
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let shift = event.modifiers.shift;
                    let position = (event.position.x.as_f32(), event.position.y.as_f32());
                    this.state.update(cx, |state, _| {
                        let world = state.screen_to_world(position.0, position.1);
                        if state.create_kind != crate::app_state::CreateKind::None {
                            // The first click of a double-click starts a drag
                            // that never leaves the spot, so it creates nothing.
                            if event.click_count >= 2 {
                                state.create_shape_at(world);
                            } else {
                                state.create_start = Some(world);
                            }
                            return;
                        }
                        // Double-clicking empty canvas drops a default shape
                        // without requiring a creation tool to be armed first.
                        if event.click_count >= 2
                            && state.document.spatial().query_point(world).is_empty()
                        {
                            state.tool.cancel();
                            state.create_default_shape_at(world);
                            return;
                        }
                        let outcome = state.tool.pointer_down(
                            &state.document,
                            &mut state.selection,
                            world,
                            shift,
                        );
                        Self::apply_outcome(outcome, state);
                    });
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let point = (event.position.x.as_f32(), event.position.y.as_f32());
                    this.state.update(cx, |state, _| {
                        state.panning = true;
                        state.last_screen = Some(point);
                    });
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let current = Self::screen_point(event);
                this.state.update(cx, |state, _| {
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
                        state.tool.cancel();
                        state.preview_transforms.clear();
                    });
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    let position = (event.position.x.as_f32(), event.position.y.as_f32());
                    this.state.update(cx, |state, _| {
                        let world = state.screen_to_world(position.0, position.1);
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
                        // Drop any stale drag preview (e.g. a drag that ended
                        // back at its origin produces no command).
                        state.preview_transforms.clear();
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
            })
    }
}

/// Paint the dot grid, then every visible node using its own descriptor.
fn paint_canvas(
    bounds: Bounds<Pixels>,
    snapshot: &CanvasSnapshot,
    window: &mut Window,
    cx: &mut App,
) {
    let width = bounds.size.width.as_f32();
    let height = bounds.size.height.as_f32();
    // Canvas matches the active theme so light and dark modes stay unified.
    let theme = &cx.theme().colors;
    let background = theme.background;
    let grid_color = theme.border.alpha(0.9);
    window.paint_quad(fill(bounds, background));

    if snapshot.grid_visible {
        paint_grid(bounds, &snapshot.camera, grid_color, window);
    }

    let viewport = pg_model::Size2D::from_f64(width as f64, height as f64);
    // Draw edges beneath nodes.
    crate::edges::paint_edges(bounds, snapshot, viewport, theme.border.alpha(0.95), window);
    let tree = pg_model::build_render_tree_for_camera(
        &snapshot.document,
        &snapshot.plugins,
        &snapshot.camera,
        viewport,
    );
    for node in tree.visible() {
        let Some(screen_bounds) = node.screen_bounds else {
            continue;
        };
        let origin = point(
            bounds.origin.x + px(screen_bounds.origin.x.to_f32()),
            bounds.origin.y + px(screen_bounds.origin.y.to_f32()),
        );
        let node_size = size(
            px(screen_bounds.size.width.to_f32().max(1.0)),
            px(screen_bounds.size.height.to_f32().max(1.0)),
        );
        let node_bounds = Bounds::new(origin, node_size);
        let is_selected = snapshot.selected.contains(&node.id);
        paint_node(
            &node.descriptor,
            node_bounds,
            is_selected,
            &snapshot.document,
            window,
            cx,
        );
    }
}

fn color_to_hsla(color: &pg_model::Color) -> gpui_kit::Hsla {
    gpui_kit::hsla(
        color.r as f32 / 255.0,
        color.g as f32 / 255.0,
        color.b as f32 / 255.0,
        color.a as f32 / 255.0,
    )
}

/// Draw one node according to its descriptor, then overlay the selection ring.
fn paint_node(
    descriptor: &pg_model::RenderDescriptor,
    bounds: Bounds<Pixels>,
    selected: bool,
    document: &Document,
    window: &mut Window,
    cx: &mut App,
) {
    const FALLBACK: gpui_kit::Hsla = gpui_kit::hsla(0.25, 0.45, 0.7, 1.0);

    match descriptor {
        pg_model::RenderDescriptor::Rect {
            corner_radius,
            fill: fill_color,
            stroke,
        } => {
            let background = fill_color.as_ref().map(color_to_hsla).unwrap_or(FALLBACK);
            let mut shape = fill(bounds, background);
            if *corner_radius > 0 {
                let radius = px(*corner_radius as f32);
                shape = shape.corner_radii(radius);
            }
            if let Some(outline) = stroke {
                shape = shape
                    .border_widths(px(outline.width.max(0) as f32))
                    .border_color(color_to_hsla(&outline.color));
            }
            window.paint_quad(shape);
        }
        pg_model::RenderDescriptor::Ellipse {
            fill: fill_color,
            stroke,
        } => {
            let center = point(
                bounds.origin.x + bounds.size.width / 2.0,
                bounds.origin.y + bounds.size.height / 2.0,
            );
            let radii = point(bounds.size.width / 2.0, bounds.size.height / 2.0);
            let background = fill_color.as_ref().map(color_to_hsla).unwrap_or(FALLBACK);
            let mut path = PathBuilder::fill();
            path.move_to(point(center.x + radii.x, center.y));
            path.arc_to(
                radii,
                px(0.0),
                true,
                true,
                point(center.x - radii.x, center.y),
            );
            path.arc_to(
                radii,
                px(0.0),
                true,
                true,
                point(center.x + radii.x, center.y),
            );
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, background);
            }
            if let Some(outline) = stroke {
                let mut border = PathBuilder::stroke(px(outline.width.max(0) as f32));
                border.move_to(point(center.x + radii.x, center.y));
                border.arc_to(
                    radii,
                    px(0.0),
                    true,
                    true,
                    point(center.x - radii.x, center.y),
                );
                border.arc_to(
                    radii,
                    px(0.0),
                    true,
                    true,
                    point(center.x + radii.x, center.y),
                );
                border.close();
                if let Ok(path) = border.build() {
                    window.paint_path(path, color_to_hsla(&outline.color));
                }
            }
        }
        pg_model::RenderDescriptor::Text { body, size, color } => {
            let text_style = window.text_style();
            let font_size = px(*size as f32);
            let run = TextRun {
                len: body.len(),
                font: text_style.font(),
                color: color_to_hsla(color),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(
                SharedString::from(body.clone()),
                font_size,
                &[run],
                None,
            );
            let _ = line.paint(
                bounds.origin,
                font_size * 1.2,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        pg_model::RenderDescriptor::Image { asset_hash, mime } => {
            // Decode through GPUI's window asset cache so a given image is
            // decoded only once regardless of how many frames paint it.
            let decoded = document
                .assets()
                .get_by_hash(asset_hash)
                .and_then(|bytes| {
                    let format = gpui_kit::ImageFormat::from_mime_type(mime)?;
                    Some(gpui_kit::Image::from_bytes(format, bytes.to_vec()))
                })
                .and_then(|image| Arc::new(image).get_render_image(window, cx));

            if let Some(render_image) = decoded {
                let corners = gpui_kit::Corners::default();
                let _ = window.paint_image(bounds, bounds, corners, render_image, 0, false);
            } else {
                // Missing or undecodable asset: keep a visible placeholder.
                let placeholder = cx.theme().colors.muted;
                window.paint_quad(fill(bounds, placeholder).corner_radii(px(4.0)));
            }
        }
        pg_model::RenderDescriptor::Group { .. } | pg_model::RenderDescriptor::Hidden => {}
    }

    if selected {
        let accent = cx.theme().colors.accent;
        let ring = fill(bounds, accent.alpha(0.0))
            .corner_radii(px(4.0))
            .border_widths(px(2.0))
            .border_color(accent);
        window.paint_quad(ring);
    }
}

/// A 20-unit dot grid that scales with the camera.
fn paint_grid(bounds: Bounds<Pixels>, camera: &Camera, color: Hsla, window: &mut Window) {
    let step = 20.0 * camera.scale.to_f64() as f32;
    if step < 4.0 {
        return;
    }
    let mut x = 0.0;
    while x <= bounds.size.width.as_f32() {
        let mut y = 0.0;
        while y <= bounds.size.height.as_f32() {
            let dot = Bounds::new(
                point(bounds.origin.x + px(x), bounds.origin.y + px(y)),
                size(px(1.0), px(1.0)),
            );
            window.paint_quad(fill(dot, color));
            y += step;
        }
        x += step;
    }
}
