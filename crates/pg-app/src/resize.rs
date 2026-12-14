//! Canvas presentation and command dispatch for the selected node.
use crate::{
    app_state::{AppState, CreateKind},
    canvas_view::{CanvasSnapshot, auto_size, canvas_layout, measure_text},
    node_ui,
};
use gpui_kit::{
    App, Bounds, CursorStyle, Pixels, Window, component::ActiveTheme, fill, point, px, size,
};
use pg_interaction::{
    ToolKind,
    resize::{Handle, ResizeDrag, commands},
};
use pg_model::{
    Document, NodeFlags, NodeId, Point2D, Rect, Size2D, SizeAdjust, Transform2D,
    collision::CollisionDrag,
};

const GAP: f64 = 14.;
const HIT: f64 = 6.;

fn eligible(node: &pg_model::Node) -> bool {
    !node.flags.contains(NodeFlags::HIDDEN)
        && !node.flags.contains(NodeFlags::LOCKED)
        && !node.flags.contains(NodeFlags::COLLAPSED)
        && node.transform.rotation.is_zero()
}

#[derive(Clone, Copy)]
pub(crate) struct Handles {
    pub id: NodeId,
    rect: Rect,
    scale: f64,
    active: Option<Handle>,
}

impl Handles {
    pub fn new(s: &AppState, layout: &Document) -> Option<Self> {
        if s.selection.len() != 1
            || s.create_kind != CreateKind::None
            || s.tool.tool() != ToolKind::Select
            || s.wiring.active()
            || s.slider.is_some()
            || s.tool.is_dragging()
            || s.panning
        {
            return None;
        }
        let id = s.selection.anchor()?;
        let node = layout.nodes().get(id)?;
        if !eligible(node) {
            return None;
        }
        let rect = layout.spatial().bounds_of(id)?.rect;
        Some(Self {
            id,
            rect,
            scale: s.camera.scale.to_f64(),
            active: s.resize.as_ref().map(|drag| drag.handle),
        })
    }
    fn position(self, handle: Handle) -> Point2D {
        handle.position(self.rect, GAP / self.scale)
    }
    pub fn hit(self, at: Point2D) -> Option<Handle> {
        Handle::ALL.into_iter().find(|&handle| {
            let delta = self.position(handle).vector_to(at);
            delta.x.abs().max(delta.y.abs()).to_f64() * self.scale <= HIT
        })
    }
    pub fn paint(
        self,
        bounds: Bounds<Pixels>,
        snapshot: &CanvasSnapshot,
        viewport: Size2D,
        window: &mut Window,
        cx: &mut App,
    ) {
        let color = gpui_kit::rgb(0x4384da);
        let screen = |handle| {
            let pos = snapshot
                .camera
                .world_to_screen(self.position(handle), viewport);
            bounds.origin + point(px(pos.x.to_f32()), px(pos.y.to_f32()))
        };
        let outline = Bounds::from_corners(screen(Handle::NW), screen(Handle::SE));
        window.paint_quad(
            fill(outline, gpui_kit::transparent_black())
                .border_color(color)
                .border_widths(px(1.)),
        );
        for handle in Handle::ALL {
            let center = screen(handle);
            let square = Bounds::new(center - point(px(4.), px(4.)), size(px(8.), px(8.)));
            window.paint_quad(
                fill(
                    square,
                    if self.active == Some(handle) {
                        color.into()
                    } else {
                        cx.theme().background
                    },
                )
                .corner_radii(px(1.5))
                .border_color(color)
                .border_widths(px(1.5)),
            );
        }
        if let Some(handle) = self.active {
            let at = screen(handle);
            let x = (at.x + px(12.))
                .min(bounds.origin.x + bounds.size.width - px(114.))
                .max(bounds.origin.x + px(6.));
            let y = (at.y + px(12.))
                .min(bounds.origin.y + bounds.size.height - px(22.))
                .max(bounds.origin.y + px(6.));
            let text = format!(
                "{:.1} × {:.1}",
                self.rect.size.width.to_f64(),
                self.rect.size.height.to_f64()
            );
            crate::canvas_view::label(&text, point(x, y), cx.theme().foreground, window, cx);
        }
    }
}

pub fn cursor(handle: Handle) -> CursorStyle {
    match handle {
        Handle::N | Handle::S => CursorStyle::ResizeUpDown,
        Handle::W | Handle::E => CursorStyle::ResizeLeftRight,
        Handle::NW | Handle::SE => CursorStyle::ResizeUpLeftDownRight,
        Handle::NE | Handle::SW => CursorStyle::ResizeUpRightDownLeft,
    }
}

impl AppState {
    pub fn begin_resize(&mut self, layout: &Document, id: NodeId, handle: Handle, at: Point2D) {
        let Some(node) = layout.nodes().get(id).filter(|n| eligible(n)) else {
            return;
        };
        self.cancel_drag();
        self.resize = ResizeDrag::begin(
            layout,
            id,
            handle,
            at,
            node_ui::minimum(node),
            self.collision_options,
        );
    }

    pub fn update_resize(&mut self, at: Point2D, shift: bool, alt: bool) {
        if let Some(drag) = self.resize.as_mut() {
            self.preview_transforms = drag.update(at, shift, alt);
        }
    }

    pub fn finish_resize(&mut self, at: Point2D, shift: bool, alt: bool) {
        self.update_resize(at, shift, alt);
        let Some(drag) = self.resize.take() else {
            return;
        };
        let changes = std::mem::take(&mut self.preview_transforms);
        self.submit_payloads(commands(
            &self.document,
            drag.id,
            SizeAdjust::Manual,
            &changes,
        ));
    }

    pub fn inspector_resize(
        &mut self,
        id: NodeId,
        mode: SizeAdjust,
        requested: Option<Size2D>,
        window: &Window,
    ) {
        self.cancel_drag();
        let layout = canvas_layout(self, |t| measure_text(window, t));
        let Some(node) = layout.nodes().get(id).filter(|n| eligible(n)) else {
            return;
        };
        let size = match mode {
            SizeAdjust::Auto => auto_size(&layout, id, node, &mut |t| measure_text(window, t)),
            SizeAdjust::Manual => {
                node_ui::manual_size(node, requested.unwrap_or(node.transform.size))
            }
        };
        self.apply_size(&layout, id, mode, size);
    }

    fn apply_size(&mut self, layout: &Document, id: NodeId, mode: SizeAdjust, size: Size2D) {
        let Some(node) = layout.nodes().get(id) else {
            return;
        };
        let t = Transform2D {
            size,
            ..node.transform
        };
        if t == node.transform && node.size_adjust == mode {
            return;
        }
        let mut scene = CollisionDrag::new(layout, [id].into(), self.collision_options);
        let mut changes = scene.resize(id, t).clone();
        changes.insert(id, t);
        self.submit_payloads(commands(&self.document, id, mode, &changes));
    }
}

#[cfg(test)]
#[path = "resize_tests.rs"]
mod tests;
