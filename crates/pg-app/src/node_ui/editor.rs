use super::{
    BlockId, Hit, MIN_SCALE, Menu, Row, View, apply, cell_text, hit_in, number, panel, property,
    set_block_text, set_cell_text, string,
};
use crate::{
    app_state::{AppState, CreateKind},
    canvas_view::CanvasPanel,
};
use gpui_kit::{
    AnyElement, Context, Entity, FocusHandle, Focusable, TextAlign, Window,
    component::input::{Escape, Input, InputEvent, InputState, Textarea, TextareaState},
    div,
    prelude::*,
    px,
};
use pg_model::{AttrValue, Document, DocumentId, NodeFlags, NodeId, Point2D, Size2D};

#[derive(Clone, Copy)]
struct Draft {
    doc: DocumentId,
    id: NodeId,
    key: &'static str,
    row: Row,
    /// Code tiles identify a block instead of a fixed panel field.
    block: Option<BlockId>,
    /// Direct shape drafts commit to the CRDT text buffer.
    direct: bool,
}

impl Draft {
    fn multiline(self) -> bool {
        matches!(self.row,Row::Text{lines,..} if lines>1)
    }
}

pub(super) fn commit_value(
    state: &mut AppState,
    id: NodeId,
    key: &str,
    value: String,
) -> pg_error::AppResult<()> {
    let Some(node) = state.engine.nodes().get(id) else {
        return Ok(());
    };
    if node.flags.contains(NodeFlags::LOCKED) {
        return Ok(());
    }
    let Some(row) = panel(node.kind).and_then(|p| p.field(key)) else {
        return Ok(());
    };
    let cmd = match row {
        Row::Number(n) => n.change(node, id, n.parse(&value)?),
        Row::Text { .. } if string(node, key).unwrap_or_default() != value => {
            Some(property(id, key, AttrValue::Str(value)))
        }
        _ => None,
    };
    if let Some(cmd) = cmd {
        state.submit_payload(cmd);
    }
    Ok(())
}

pub(crate) struct Editor {
    state: Entity<AppState>,
    canvas: FocusHandle,
    input: Entity<InputState>,
    textarea: Entity<TextareaState>,
    draft: Option<Draft>,
    pub(crate) error: Option<crate::ui_error::UiError>,
    pub(crate) menu: Menu,
    pub(crate) view: View,
}

impl Editor {
    /// Whether a text draft is currently active in this editor.
    pub(crate) fn is_editing(&self) -> bool {
        self.draft.is_some()
    }

    /// Node whose original canvas text is currently hidden by an editor.
    pub(crate) fn editing_node(&self) -> Option<NodeId> {
        self.draft
            .filter(|draft| draft.direct)
            .map(|draft| draft.id)
    }

    fn editor_style(&self, align: TextAlign, font_size: f32, height: f32) -> impl IntoElement {
        let font_size = px(font_size);
        Input::new(&self.input)
            .appearance(false)
            .bordered(false)
            .focus_bordered(false)
            .text_size(font_size)
            .line_height(font_size * 1.2)
            .px(px(crate::canvas_view::TEXT_PADDING as f32))
            .h(px(height))
            .min_h(px(height))
            .text_align(align)
            .into_any_element()
    }

    pub(crate) fn new(
        state: Entity<AppState>,
        canvas: FocusHandle,
        window: &mut Window,
        cx: &mut Context<CanvasPanel>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let textarea = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(true));
        cx.subscribe_in(
            &input,
            window,
            |panel, _, event: &InputEvent, window, cx| {
                panel.editor.on_event(false, event, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &textarea,
            window,
            |panel, _, event: &InputEvent, window, cx| {
                panel.editor.on_event(true, event, window, cx);
            },
        )
        .detach();
        Self {
            state,
            canvas,
            input,
            textarea,
            error: None,
            draft: None,
            menu: None,
            view: View::default(),
        }
    }

    fn cancel(
        panel: &mut CanvasPanel,
        _: &Escape,
        window: &mut Window,
        cx: &mut Context<CanvasPanel>,
    ) {
        let editor = &mut panel.editor;
        let composing = if editor.draft.is_some_and(Draft::multiline) {
            editor.textarea.read(cx).is_composing()
        } else {
            editor.input.read(cx).is_composing()
        };
        if composing {
            cx.propagate();
            return;
        }
        editor.draft = None;
        editor.error = None;
        editor.canvas.focus(window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn on_event(
        &mut self,
        multi: bool,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<CanvasPanel>,
    ) {
        if !self.draft.is_some_and(|d| d.multiline() == multi) {
            return;
        }
        match event {
            InputEvent::PressEnter { secondary, .. } if !multi || *secondary => {
                if self.finish(true, cx) {
                    self.canvas.focus(window, cx);
                }
            }
            InputEvent::Blur => {
                let focused = if multi {
                    self.textarea.focus_handle(cx)
                } else {
                    self.input.focus_handle(cx)
                };
                if !focused.is_focused(window) {
                    self.finish(false, cx);
                }
            }
            InputEvent::Change => {
                if self.error.take().is_some() {
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn finish(&mut self, keep_invalid: bool, cx: &mut Context<CanvasPanel>) -> bool {
        let Some(d) = self.draft.take() else {
            return true;
        };
        let value = if d.multiline() {
            self.textarea.read(cx).value()
        } else {
            self.input.read(cx).value()
        };
        self.error = self.state.update(cx, |s, ctx| {
            if s.engine.document().id != d.doc {
                return None;
            }
            if d.direct {
                // Mind-map / panel-less nodes store their text in the canonical
                // CRDT buffer so editing and rendering share one source.
                if let Some(node) = s.engine.nodes().get(d.id)
                    && !node.flags.contains(NodeFlags::LOCKED)
                    && crate::node_paint::shape_text(&s.engine, d.id, node) != value.as_ref()
                {
                    s.set_node_text(d.id, &value);
                }
                ctx.notify();
                None
            } else if let Some(block) = d.block {
                let error = set_block_text(s, d.id, block, value.to_string())
                    .err()
                    .map(crate::ui_error::UiError::from);
                ctx.notify();
                error
            } else if s
                .engine
                .nodes()
                .get(d.id)
                .is_some_and(|node| node.kind == pg_model::COMPOSITE_KIND)
            {
                let error = set_cell_text(s, d.id, d.key, value.to_string())
                    .err()
                    .map(crate::ui_error::UiError::from);
                ctx.notify();
                error
            } else {
                let error = commit_value(s, d.id, d.key, value.to_string())
                    .err()
                    .map(crate::ui_error::UiError::from);
                ctx.notify();
                error
            }
        });
        if keep_invalid && self.error.is_some() {
            self.draft = Some(d);
        }
        cx.notify();
        self.draft.is_none()
    }

    pub(crate) fn begin_edit_label(
        &mut self,
        layout: &Document,
        window: &mut Window,
        cx: &mut Context<CanvasPanel>,
    ) -> bool {
        let Some(id) = self.state.read(cx).selection.anchor() else {
            return false;
        };
        let Some(node) = layout.nodes().get(id) else {
            return false;
        };
        if node.flags.contains(NodeFlags::LOCKED) || !layout.is_node_visible(id) {
            return false;
        }
        if let Some(spec) = panel(node.kind) {
            let field = spec
                .keys()
                .into_iter()
                .find_map(|key| match spec.field(key) {
                    Some(row @ Row::Text { .. }) => Some((key, row)),
                    _ => None,
                });
            if let Some((key, row)) = field {
                let text = cell_text(node, key);
                let d = Draft {
                    doc: layout.id,
                    id,
                    key,
                    row,
                    block: None,
                    direct: false,
                };
                self.draft = Some(d);
                if d.multiline() {
                    self.textarea
                        .update(cx, |input, ctx| input.set_value(text, window, ctx));
                    self.textarea.focus_handle(cx).focus(window, cx);
                } else {
                    self.input.update(cx, |input, ctx| {
                        input.set_value(text, window, ctx);
                    });
                    self.input.focus_handle(cx).focus(window, cx);
                }
                cx.notify();
                return true;
            }
            return false;
        }
        if !matches!(
            node.kind.get().as_u128(),
            crate::node_registry::RECT | crate::node_registry::ELLIPSE | crate::node_registry::TEXT
        ) {
            return false;
        }
        let text = crate::node_paint::shape_text(layout, id, node);
        self.draft = Some(Draft {
            doc: layout.id,
            id,
            key: "label",
            row: Row::Text {
                key: "label",
                placeholder: "",
                lines: 1,
            },
            block: None,
            direct: true,
        });
        self.input.update(cx, |input, ctx| {
            input.set_value(text, window, ctx);
            input.select_all(window, ctx);
        });
        self.input.focus_handle(cx).focus(window, cx);
        cx.notify();
        true
    }

    pub(crate) fn press(
        &mut self,
        layout: &Document,
        position: (f32, f32),
        window: &mut Window,
        cx: &mut Context<CanvasPanel>,
    ) -> bool {
        let committed = self.draft.is_some();
        self.error = None;
        self.finish(false, cx);
        let s = self.state.read(cx);
        let layout = if committed { &s.engine } else { layout };
        let menu = self.menu.take();
        if s.create_kind != CreateKind::None
            || s.tool.tool() != pg_interaction::ToolKind::Select
            || s.camera.scale.to_f64() < MIN_SCALE
        {
            return false;
        }
        let at = s.screen_to_world(position.0, position.1);
        let viewport = s
            .camera
            .visible_world_rect(Size2D::from_f64(s.viewport.0 as f64, s.viewport.1 as f64));
        let Some(action) = hit_in(layout, at, menu, &self.view, Some(viewport)) else {
            return false;
        };
        let (id, commands) = match action {
            Hit::Paste(id) => {
                let image = cx.read_from_clipboard().and_then(|item| {
                    item.entries().iter().find_map(|e| match e {
                        gpui_kit::ClipboardEntry::Image(img) => Some(img.clone()),
                        _ => None,
                    })
                });
                self.error = image
                    .is_none()
                    .then(|| crate::ui_error::UiError::local(pg_error::ErrorCode::ClipboardEmpty));
                self.state.update(cx, |s, ctx| {
                    if let Some(image) = image
                        && let Some(kind) = s.engine.nodes().get(id).map(|node| node.kind)
                    {
                        super::paste_clipboard_image(s, id, &image, kind);
                    }
                    ctx.notify();
                });
                return true;
            }
            Hit::Slide(slider) => {
                self.state.update(cx, |s, ctx| {
                    apply(s, slider.id, vec![]);
                    s.slider = Some(slider);
                    ctx.notify();
                });
                cx.notify();
                return true;
            }
            Hit::EditBlock(id, block) => {
                let Some(node) = layout.nodes().get(id) else {
                    return false;
                };
                let Some(text) = pg_model::blocks_of(node)
                    .and_then(|blocks| blocks.block(block).map(|b| b.text.clone()))
                else {
                    return false;
                };
                let row = Row::Text {
                    key: "composite.code",
                    placeholder: "输入代码…",
                    lines: 3,
                };
                let d = Draft {
                    doc: layout.id,
                    id,
                    key: "composite.code",
                    row,
                    block: Some(block),
                    direct: false,
                };
                self.draft = Some(d);
                self.state.update(cx, |s, ctx| {
                    apply(s, id, vec![]);
                    ctx.notify();
                });
                self.textarea
                    .update(cx, |input, ctx| input.set_value(text, window, ctx));
                self.textarea.focus_handle(cx).focus(window, cx);
                cx.notify();
                return true;
            }
            Hit::Edit(id, key) => {
                let Some(node) = layout.nodes().get(id) else {
                    return false;
                };
                let Some(row) = panel(node.kind).and_then(|spec| spec.field(key)) else {
                    return false;
                };
                let text = match row {
                    Row::Number(n) => n.format(n.read(node)),
                    _ if node.kind == pg_model::COMPOSITE_KIND => cell_text(node, key),
                    _ => string(node, key).unwrap_or_default().to_owned(),
                };
                let d = Draft {
                    doc: layout.id,
                    id,
                    key,
                    row,
                    block: None,
                    direct: false,
                };
                self.draft = Some(d);
                if d.multiline() {
                    self.textarea
                        .update(cx, |input, ctx| input.set_value(text, window, ctx));
                    self.textarea.focus_handle(cx).focus(window, cx);
                } else {
                    self.input.update(cx, |input, ctx| {
                        input.set_value(text, window, ctx);
                        if matches!(row, Row::Number(_)) {
                            input.select_all(window, ctx);
                        }
                    });
                    self.input.focus_handle(cx).focus(window, cx);
                }
                (id, vec![])
            }
            Hit::View(id, key, index) => {
                self.view.set(id, key, index);
                (id, vec![])
            }
            Hit::Choose(id, key) => {
                self.menu = Some((id, key));
                (id, vec![])
            }
            Hit::Media(id) => (id, vec![]),
            Hit::RemoveBlock(id, block) => {
                let Some(node) = layout.nodes().get(id) else {
                    return false;
                };
                let mut blocks = pg_model::CompositeBlocks::from_attributes(&node.attributes)
                    .unwrap_or_else(pg_model::CompositeBlocks::with_defaults);
                if blocks.remove(block).is_err() {
                    return false;
                }
                (id, vec![blocks.command(id)])
            }
            Hit::Submit(id, commands) => (id, commands),
            Hit::Dismiss => {
                cx.notify();
                return true;
            }
        };
        self.state.update(cx, |s, ctx| {
            apply(s, id, commands);
            ctx.notify();
        });
        cx.notify();
        true
    }

    pub(crate) fn scroll(
        &mut self,
        layout: &Document,
        event: &gpui_kit::ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<CanvasPanel>,
    ) -> bool {
        let state = self.state.read(cx);
        let at = state.screen_to_world(event.position.x.as_f32(), event.position.y.as_f32());
        let Some(id) = pg_interaction::tool::hit_test(layout, at) else {
            return false;
        };
        let Some(node) = layout.nodes().get(id) else {
            return false;
        };
        if node.flags.contains(NodeFlags::COLLAPSED) || state.camera.scale.to_f64() < MIN_SCALE {
            return false;
        }
        let Some(spec) = panel(node.kind) else {
            return false;
        };
        let Some(bounds) = layout.spatial().bounds_of(id) else {
            return false;
        };
        let local = Point2D::ORIGIN + bounds.rect.origin.vector_to(at);
        let delta = match event.delta {
            gpui_kit::ScrollDelta::Lines(d) => f64::from(d.y) * 18.,
            gpui_kit::ScrollDelta::Pixels(d) => {
                f64::from(d.y.as_f32()) / state.camera.scale.to_f64()
            }
        };
        if self
            .view
            .scroll(spec, id, node.transform.size, local, delta)
        {
            self.finish(false, cx);
            self.menu = None;
            cx.notify();
            return true;
        }
        false
    }

    pub(crate) fn overlay(
        &self,
        layout: &Document,
        cx: &Context<CanvasPanel>,
    ) -> Option<AnyElement> {
        let draft = self.draft?;
        let Draft { doc, id, key, .. } = draft;
        if doc != layout.id {
            return None;
        }
        let state = self.state.read(cx);
        let node = layout.nodes().get(id)?;
        if draft.direct {
            return self.direct_overlay(layout, id, state, cx);
        }
        let r = if let Some(block) = draft.block {
            super::block_tile_rect(layout, id, block, &self.view)?
        } else {
            let spec = panel(node.kind)?;
            let cell = spec
                .cells(id, node.transform.size, &self.view)
                .into_iter()
                .find(|c| c.row.key() == Some(key))?;
            cell.bounds
        };
        let numeric = matches!(draft.row, Row::Number(_));
        let r = if numeric { number::parts(r).input } else { r };
        let origin = layout.spatial().bounds_of(id)?.rect.origin;
        let point = origin + Point2D::ORIGIN.vector_to(r.origin);
        let view = Size2D::from_f64(state.viewport.0 as f64, state.viewport.1 as f64);
        let p = state.camera.world_to_screen(point, view);
        let scale = state.camera.scale.to_f32();
        let height =
            (r.size.height.to_f32() * scale).max(if draft.multiline() { 76. } else { 32. });
        let width = (r.size.width.to_f32() * scale).max(1.);
        Some(
            div()
                .absolute()
                .left(px(p.x.to_f32()))
                .top(px(
                    p.y.to_f32() + (r.size.height.to_f32() * scale - height) / 2.
                ))
                .w(px(width))
                .h(px(height))
                .flex()
                .items_center()
                .occlude()
                .capture_action(cx.listener(Self::cancel))
                .on_key_down(|_, _, cx| cx.stop_propagation())
                .child(if draft.multiline() {
                    Textarea::new(&self.textarea)
                        .appearance(false)
                        .bordered(false)
                        .text_size(px(16.))
                        .line_height(px(19.2))
                        .px(px(crate::canvas_view::TEXT_PADDING as f32))
                        .h(px(height))
                        .into_any_element()
                } else {
                    self.editor_style(TextAlign::Left, 16., height)
                        .into_any_element()
                })
                .into_any_element(),
        )
    }

    /// Overlay for a direct attribute draft (e.g. a rectangle's `label`).
    /// Positions the input over the node's body rectangle.
    fn direct_overlay(
        &self,
        layout: &Document,
        id: NodeId,
        state: &AppState,
        cx: &Context<CanvasPanel>,
    ) -> Option<AnyElement> {
        let bounds = layout.spatial().bounds_of(id)?.rect;
        let node = layout.nodes().get(id)?;
        let style = pg_model::resolve_style_from_attributes(&node.attributes);
        let scale = state.camera.scale.to_f32();
        let font_size = state.font.resolve(&style) as f32 * scale;
        let pad = crate::canvas_view::TEXT_PADDING as f32 * scale;
        let view = Size2D::from_f64(state.viewport.0 as f64, state.viewport.1 as f64);
        let p = state.camera.world_to_screen(bounds.origin, view);
        let width = (bounds.size.width.to_f64() * scale as f64).max(72.) as f32;
        let height = (bounds.size.height.to_f64() * scale as f64).max(32.) as f32;
        Some(
            div()
                .absolute()
                .left(px(p.x.to_f32() + pad))
                .top(px(p.y.to_f32()))
                .w(px((width - pad * 2.).max(1.)))
                .h(px(height))
                .occlude()
                .capture_action(cx.listener(Self::cancel))
                .on_key_down(|_, _, cx| cx.stop_propagation())
                .child(
                    self.editor_style(TextAlign::Center, font_size, height)
                        .into_any_element(),
                )
                .into_any_element(),
        )
    }
}
