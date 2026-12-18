//! Canvas panel: renders the document's render tree and handles pointer
//! interaction. The canvas reads and mutates shared [`AppState`] rather than
//! owning document state itself.

mod arrange;
mod find;
mod guides;
mod image;
mod layout;
mod mindmap;
mod paint;
mod palette;
pub(crate) use layout::{TEXT_PADDING, auto_size, canvas_layout, measure_text, text_box_size};
pub(crate) use paint::label;
use paint::paint_canvas;
use std::{sync::Arc, time::Instant};

use crate::{
    actions,
    app_state::AppState,
    canvas_view::image::MediaKind,
    clipboard_ui::{GpuiClipboard, SystemClipboard},
};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, KeyUpEvent,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, ScrollEvent,
    Subscription, Window, canvas,
    component::{
        Icon, IconName, Sizable,
        dock::{BasePanel, Panel, PanelEvent},
        h_flex,
    },
    div,
    prelude::*,
};
use pg_interaction::{
    ToolOutcome,
    wires::{Preview, WireLayout},
};
use pg_model::{Camera, Document, NodeId, PluginRegistry};

/// The canvas owns focus and transient editor widgets. Document edits go through AppState.
pub struct CanvasPanel {
    empty_click: crate::creation::EmptyClick,
    find: Option<find::Find>,
    palette: Option<palette::Palette>,
    pub(crate) editor: crate::node_ui::Editor,
    /// Right-click menu state and the press that may become one.
    context_menu: Option<crate::context_menu::State>,
    right_press: Option<crate::context_menu::Press>,
    state: gpui_kit::Entity<AppState>,
    focus_handle: FocusHandle,
    /// Dropping this would stop the blur listener that releases held pan keys.
    _blur_subscription: Subscription,
    layout: layout::LayoutCache,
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
            this.context_menu = None;
            this.right_press = None;
            this.empty_click.clear();
            this.state.update(cx, |state, _| {
                state.pan_keys.clear();
                state.cancel_drag();
            });
            cx.notify();
        });
        Self {
            empty_click: Default::default(),
            find: None,
            palette: None,
            context_menu: None,
            right_press: None,
            editor: crate::node_ui::Editor::new(state.clone(), focus_handle.clone(), window, cx),
            state,
            focus_handle,
            _blur_subscription,
            layout: layout::LayoutCache::default(),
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
            ToolOutcome::PreviewTransform(transforms)
            | ToolOutcome::PreviewSnapped { transforms, .. } => {
                state.preview_transforms = transforms.into_iter().collect();
            }
            ToolOutcome::CameraPan(delta) => state.camera.pan_by_screen_delta(delta),
            ToolOutcome::SelectionChanged | ToolOutcome::None => {}
        }
        state.drain_external_edits();
    }

    fn finish_tool_drag(state: &mut AppState, world: pg_model::Point2D) {
        let mut sequence = state.document.lamport();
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
    }

    /// Run a right-click menu item. Returns true when a menu was open.
    fn activate_menu_item(
        &mut self,
        item: crate::context_menu::Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let crate::context_menu::Action::InsertMedia(kind) = item.action
            && let Some(menu) = self.context_menu
            && let Some(node) = menu.node
            && self.state.read(cx).document.is_node_visible(node)
        {
            self.context_menu = None;
            self.pick_media_file(
                node,
                match kind {
                    pg_model::BlockKind::Image => MediaKind::Image,
                    pg_model::BlockKind::Video => MediaKind::Video,
                    _ => MediaKind::Audio,
                },
                crate::node_ui::MediaTarget::Append,
                cx,
            );
            self.focus_handle.focus(window, cx);
            cx.notify();
            return true;
        }
        let menu = match self.context_menu.take() {
            Some(menu) => menu,
            None => return false,
        };
        self.state.update(cx, |state, scx| {
            crate::context_menu::activate(state, menu, item, window);
            scx.notify();
        });
        if item.action == crate::context_menu::Action::Inspect {
            window.dispatch_action(Box::new(actions::ShowInspector), cx);
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
        true
    }

    /// Feed a key press or release into keyboard panning.
    fn set_pan_key(
        &mut self,
        keystroke: &Keystroke,
        pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::pan_loop::set_pan_key(&self.state, keystroke, pressed, cx) {
            crate::pan_loop::start_pan_loop(&self.state, cx.weak_entity(), window, cx);
        }
    }
}

/// Immutable paint-time snapshot of the shared [`AppState`], prepared in
/// `render` and handed to the canvas paint closure.
pub(crate) struct CanvasSnapshot {
    creation: Option<(pg_model::Rect, pg_model::RenderDescriptor)>,
    pub(crate) card_view: crate::node_ui::View,
    pub(crate) context_menu: Option<crate::context_menu::State>,
    pub(crate) context_menu_hovered: Option<crate::context_menu::Item>,
    pub(crate) camera: Camera,
    font: crate::seed::CanvasFont,
    pub(crate) plugins: Arc<PluginRegistry>,
    pub(crate) document: Arc<Document>,
    pub(crate) wires: Arc<WireLayout>,
    pub(crate) wire_preview: Preview,
    pub(crate) edge: Option<pg_model::EdgeId>,
    pub(crate) wire_hint: Option<String>,
    pub(crate) cursor: pg_model::Point2D,
    pub(crate) grid_visible: bool,
    pub(crate) snap_guides: Vec<pg_interaction::SnapGuide>,
    pub(crate) slider: Option<crate::node_ui::SliderDrag>,
    pub(crate) handles: Option<crate::resize::Handles>,
    pub(crate) selection: pg_interaction::Selection,
    pub(crate) card_menu: Option<(NodeId, &'static str)>,
}

impl BasePanel for CanvasPanel {
    fn panel_name(&self) -> &'static str {
        "canvas"
    }
}

impl Panel for CanvasPanel {
    fn tab_name(&self, cx: &gpui_kit::App) -> Option<gpui_kit::SharedString> {
        Some(self.state.read(cx).document_title.clone().into())
    }
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.state.read(cx).document_title.clone();
        h_flex()
            .gap_1()
            .child(Icon::new(IconName::Square).small())
            .child(title)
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
        let (layout, wires) = self
            .layout
            .get(state, |text, size| measure_text(window, text, size));
        let find = self.find_overlay(&layout, cx);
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
        let menu_layout = Arc::clone(&layout);
        let scroll_layout = Arc::clone(&layout);
        let editor = self.editor.overlay(&layout, cx);
        let origin = state.canvas_origin;
        let menu_hovered = self
            .context_menu
            .and_then(|menu| menu.hit(mouse.x.as_f32() - origin.0, mouse.y.as_f32() - origin.1));
        let snapshot = CanvasSnapshot {
            selection: state.selection.clone(),
            card_view: self.editor.view.clone(),
            creation: crate::creation::preview(state),
            context_menu: self.context_menu,
            context_menu_hovered: menu_hovered,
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
            font: state.font.clone(),
            plugins: Arc::clone(&state.plugins),
            document: Arc::clone(&layout),
            grid_visible: state.grid_visible,
            snap_guides: state.tool.snap_guides().to_vec(),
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
                let key = event.keystroke.key.as_str();
                let modified = event.keystroke.modifiers.modified();
                if key == "space" && !modified {
                    this.open_palette(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.handle_mindmap_shortcut(event, window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if key == "escape" {
                    this.editor.menu = None;
                    this.context_menu = None;
                    this.right_press = None;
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
            .on_action(cx.listener(|this, _: &actions::FindNodes, window, cx| {
                this.open_find(window, cx);
            }))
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
                    // An image on the clipboard goes into the selected
                    // composite note; text and graph payloads keep the
                    // normal paste path.
                    let image = cx.read_from_clipboard().and_then(|item| {
                        item.entries().iter().find_map(|e| match e {
                            gpui_kit::ClipboardEntry::Image(img) => Some(img.clone()),
                            _ => None,
                        })
                    });
                    let handled = image.is_some_and(|image| {
                        this.state
                            .update(cx, |state, _| state.paste_clipboard_image(&image))
                    });
                    if !handled {
                        let text = GpuiClipboard::new(window, cx).read_text();
                        this.state.update(cx, |state, _| {
                            if let Err(error) = state.paste_from_system(text) {
                                log::warn!(target: "graphite", "paste failed: {error}");
                            }
                        });
                    }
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
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                if this.editor.scroll(&scroll_layout, event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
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
                    this.editor.menu = None;
                    this.context_menu = None;
                    let (x, y) = (event.position.x.as_f32(), event.position.y.as_f32());
                    let at = this.state.read(cx).screen_to_world(x, y);
                    let node = pg_interaction::tool::hit_test(&menu_layout, at);
                    let origin = this.state.read(cx).canvas_origin;
                    this.right_press = Some(crate::context_menu::Press {
                        at: (x - origin.0, y - origin.1),
                        world: at,
                        node,
                    });
                    // Focus the canvas so keyboard shortcuts keep working.
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseUpEvent, _, cx| {
                    let press = this.right_press.take();
                    if this.state.read(cx).wiring.slicing() {
                        this.state.update(cx, |s, _| {
                            let at = s.screen_to_world(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                            );
                            s.finish_slice(&slice_end, &slice_release, at);
                        });
                        App::notify(cx, this.state.entity_id());
                    } else if let Some(press) = press {
                        let origin = this.state.read(cx).canvas_origin;
                        let at = (
                            event.position.x.as_f32() - origin.0,
                            event.position.y.as_f32() - origin.1,
                        );
                        this.context_menu = Some(
                            crate::context_menu::State::new(at, press.world, press.node)
                                .with_node_actions(&this.state.read(cx).document)
                                .fit(this.state.read(cx).viewport),
                        );
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.right_press = None;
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
                    // The right-click menu is canvas-local; consume the click
                    // before any canvas interaction if it lands on an item.
                    if let Some(menu) = this.context_menu {
                        let origin = this.state.read(cx).canvas_origin;
                        let local = (
                            event.position.x.as_f32() - origin.0,
                            event.position.y.as_f32() - origin.1,
                        );
                        if let Some(item) = menu.hit(local.0, local.1)
                            && this.activate_menu_item(item, window, cx)
                        {
                            cx.stop_propagation();
                            return;
                        }
                        this.context_menu = None;
                        cx.notify();
                    }
                    if this.state.read(cx).wiring.slicing() {
                        return;
                    }
                    if this.handle_subtree_press(event, &layout, window, cx) {
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    this.focus_handle.focus(window, cx);
                    let shift = event.modifiers.shift;
                    this.state.update(cx, |state, _| state.edit_error = None);
                    let position = (event.position.x.as_f32(), event.position.y.as_f32());
                    if this.editor.menu.is_some()
                        && this.editor.press(&layout, position, window, cx)
                    {
                        return;
                    }
                    let over_port = wires
                        .port_at(
                            this.state.read(cx).screen_to_world(position.0, position.1),
                            false,
                        )
                        .is_some();
                    if !over_port
                        && event.click_count == 2
                        && this.attach_media(&layout, position, cx)
                    {
                        return;
                    }
                    if !event.modifiers.alt
                        && !over_port
                        && this.editor.press(&layout, position, window, cx)
                    {
                        this.empty_click.clear();
                        return;
                    }
                    // Edge drag resizes the selected node; the center stays
                    // free for the normal move drag. Ports and in-node controls
                    // above already claimed their clicks.
                    if !over_port && !event.modifiers.alt {
                        let at = this.state.read(cx).screen_to_world(position.0, position.1);
                        if let Some(h) = handles
                            && let Some(handle) = h.hit(at)
                        {
                            this.editor.menu = None;
                            this.empty_click.clear();
                            this.state
                                .update(cx, |s, _| s.begin_resize(&layout, h.id, handle, at));
                            cx.notify();
                            return;
                        }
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
                        let outcome = state.tool_pointer_down(&layout, world, shift);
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
                    // A held right button starts as a pending click; crossing
                    // the slice threshold turns it into a wire-cut drag.
                    if let Some(press) = this.right_press
                        && crate::context_menu::crossed_slice_threshold(
                            press.at,
                            state.canvas_origin,
                            current,
                        )
                    {
                        this.right_press = None;
                        state.begin_slice(&slice_start, &slice_wires, press.world);
                        state.wiring.update(&slice_move, &moving, world);
                    }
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
                    if state.tool.is_moving_subtree()
                        && event.pressed_button != Some(MouseButton::Left)
                    {
                        state.cancel_drag();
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
                cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                    let position = (event.position.x.as_f32(), event.position.y.as_f32());
                    this.state.update(cx, |state, _| {
                        if state.tool.is_moving_subtree() && !this.focus_handle.is_focused(window) {
                            state.cancel_drag();
                            return;
                        }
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
                        Self::finish_tool_drag(state, world);
                    });
                    App::notify(cx, this.state.entity_id());
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.state.update(cx, |state, scx| {
                        // GPUI reports no hover after a key press, even when
                        // the pointer stayed over the canvas during zoom.
                        if state.tool.is_moving_subtree()
                            && window.last_input_was_keyboard()
                            && this.focus_handle.is_focused(window)
                        {
                            let (x, y) = (event.position.x.as_f32(), event.position.y.as_f32());
                            if (0.0..state.viewport.0).contains(&(x - state.canvas_origin.0))
                                && (0.0..state.viewport.1).contains(&(y - state.canvas_origin.1))
                            {
                                Self::finish_tool_drag(state, state.screen_to_world(x, y));
                                scx.notify();
                                return;
                            }
                        }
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
            .children(self.arrange_overlay(cx))
            .children(editor)
            .children(self.palette_overlay(cx))
            .children(find)
    }
}
