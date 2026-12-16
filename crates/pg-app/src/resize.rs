//! Canvas presentation and command dispatch for the selected node.
use crate::{
    app_state::{AppState, CreateKind},
    canvas_view::{CanvasSnapshot, auto_size, canvas_layout, measure_text},
    node_ui,
};
use gpui_kit::{App, Bounds, CursorStyle, Pixels, Window, component::ActiveTheme, point, px};
use pg_interaction::{
    ToolKind,
    resize::{Handle, ResizeDrag, commands},
};
use pg_model::{
    Document, NodeFlags, NodeId, Point2D, Rect, Size2D, SizeAdjust, Transform2D,
    collision::CollisionDrag,
};

const BAND: f64 = 10.;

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
    /// Anchor point of an edge/corner on the node itself, used by gesture
    /// tests to start a drag from the grabbed edge.
    #[cfg(test)]
    pub fn position(self, handle: Handle) -> Point2D {
        handle.position(self.rect, 0.)
    }
    /// Resolve a point inside the selected node's bounds to a resize handle by
    /// proximity to an edge. The center stays free for the normal move drag.
    /// The band is measured in screen pixels so it feels the same at any zoom.
    pub fn hit(self, at: Point2D) -> Option<Handle> {
        if !self.rect.contains(at) {
            return None;
        }
        let min = self.rect.min();
        let max = self.rect.max();
        let scale = self.scale;
        let left = (at.x - min.x).to_f64() * scale;
        let right = (max.x - at.x).to_f64() * scale;
        let top = (at.y - min.y).to_f64() * scale;
        let bottom = (max.y - at.y).to_f64() * scale;
        // Keep at least the middle half of each axis for the move drag, even
        // when the node is tiny on screen.
        let band_x = BAND.min((left + right) * 0.25);
        let band_y = BAND.min((top + bottom) * 0.25);
        let near_left = left <= band_x;
        let near_right = right <= band_x;
        let near_top = top <= band_y;
        let near_bottom = bottom <= band_y;
        let west = left <= right;
        let north = top <= bottom;
        match (near_left || near_right, near_top || near_bottom) {
            (true, true) => Some(match (west, north) {
                (true, true) => Handle::NW,
                (false, true) => Handle::NE,
                (true, false) => Handle::SW,
                (false, false) => Handle::SE,
            }),
            (true, false) => Some(if west { Handle::W } else { Handle::E }),
            (false, true) => Some(if north { Handle::N } else { Handle::S }),
            (false, false) => None,
        }
    }

    /// Paint the live size readout during a resize. The static handles are
    /// intentionally not drawn: resizing starts from the node's edges.
    pub fn paint(
        self,
        bounds: Bounds<Pixels>,
        snapshot: &CanvasSnapshot,
        viewport: Size2D,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(handle) = self.active else {
            return;
        };
        let center = handle.position(self.rect, 0.);
        let pos = snapshot.camera.world_to_screen(center, viewport);
        let at = bounds.origin + point(px(pos.x.to_f32()), px(pos.y.to_f32()));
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
        let layout = canvas_layout(self, |t, size| measure_text(window, t, size));
        let Some(node) = layout.nodes().get(id).filter(|n| eligible(n)) else {
            return;
        };
        let size = match mode {
            SizeAdjust::Auto => auto_size(&self.font, &layout, id, node, &mut |t, size| {
                measure_text(window, t, size)
            }),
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
