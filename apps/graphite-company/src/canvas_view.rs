//! Canvas panel: renders the document's render tree and handles pointer
//! interaction. The canvas reads and mutates shared [`AppState`] rather than
//! owning document state itself.

pub(crate) mod arrange;
pub(crate) mod find;
mod image;
mod layout;
mod mindmap;
mod paint;
pub(crate) mod palette;
mod render;
pub(crate) use layout::{TEXT_PADDING, auto_size, canvas_layout, measure_text};
pub(crate) use paint::paint_grid;
pub(crate) use pg_canvas_ui::paint::label;
use std::sync::Arc;

use crate::{actions, app_state::AppState, canvas_view::image::MediaKind};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Keystroke, MouseMoveEvent,
    Subscription, Window,
    component::{
        Icon, IconName, Sizable,
        dock::{BasePanel, Panel, PanelEvent},
        h_flex,
    },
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
            ToolOutcome::Rejected { code, message } => {
                state.edit_error = Some(crate::ui_error::UiError::from(pg_error::AppError::new(
                    code, message,
                )));
            }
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
        let mut sequence = state.engine.lamport();
        let outcome = state.tool.pointer_up(
            &state.engine,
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
        if let crate::context_menu::Action::InsertBlock(kind) = item.action
            && let Some(menu) = self.context_menu.as_ref()
            && let Some(node) = menu.node
            && self.state.read(cx).engine.is_node_visible(node)
        {
            self.context_menu = None;
            match kind {
                graphite_notes::BlockKind::Code => {
                    self.state.update(cx, |state, _| {
                        if crate::node_ui::insert_code_block(state, node).is_some() {
                            state.selection.select(node);
                        }
                    });
                }
                graphite_notes::BlockKind::Image
                | graphite_notes::BlockKind::Video
                | graphite_notes::BlockKind::Audio => {
                    let media = match kind {
                        graphite_notes::BlockKind::Image => MediaKind::Image,
                        graphite_notes::BlockKind::Video => MediaKind::Video,
                        _ => MediaKind::Audio,
                    };
                    self.pick_media_file(node, media, crate::node_ui::MediaTarget::Append, cx);
                }
                _ => return false,
            }
            self.focus_handle.focus(window, cx);
            cx.notify();
            return true;
        }
        let menu = match self.context_menu.take() {
            Some(menu) => menu,
            None => return false,
        };
        if item.action == crate::context_menu::Action::Create(crate::node_registry::EMPLOYEE) {
            self.request_reference(menu.world, window, cx);
            return true;
        }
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

    fn request_reference(
        &self,
        at: pg_model::Point2D,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let document = self.state.read(cx).engine.document().id;
        window.dispatch_action(
            Box::new(actions::CreateNode {
                kind: crate::node_registry::EMPLOYEE,
                at: Some((document, at)),
            }),
            cx,
        );
        cx.notify();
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

pub(crate) fn paste_clipboard(panel: &mut CanvasPanel, cx: &mut gpui_kit::Context<CanvasPanel>) {
    let image = cx.read_from_clipboard().and_then(|item| {
        item.entries().iter().find_map(|entry| match entry {
            gpui_kit::ClipboardEntry::Image(image) => Some(image.clone()),
            _ => None,
        })
    });
    let handled = image.is_some_and(|image| {
        panel
            .state
            .update(cx, |state, _| state.paste_clipboard_image(&image))
    });
    if !handled {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        panel.state.update(cx, |state, _| {
            if let Err(error) = state.paste_from_system(text) {
                log::warn!(target: "graphite", "paste failed: {error}");
            }
        });
    }
    cx.notify();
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
    pub(crate) wiring_active: bool,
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
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn panel_name(&self) -> &'static str {
        "canvas"
    }
}

impl Panel for CanvasPanel {
    fn tab_name(&self, cx: &gpui_kit::App) -> Option<gpui_kit::SharedString> {
        Some(self.state.read(cx).document_title.clone().into())
    }
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let title = format!("{}{}", s.document_title, if s.dirty { " •" } else { "" });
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
