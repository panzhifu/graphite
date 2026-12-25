use gpui_kit::{App, Bounds, CursorStyle, Pixels, Window, component::ActiveTheme, point, px};
use pg_interaction::resize::Handle;
use pg_model::{NodeId, Point2D, Rect, Size2D};
const BAND: f64 = 10.;
#[derive(Clone, Copy)]
pub struct Handles {
    pub id: NodeId,
    pub rect: Rect,
    scale: f64,
    active: Option<Handle>,
}

impl Handles {
    pub fn new(id: NodeId, rect: Rect, scale: f64, active: Option<Handle>) -> Self {
        Self {
            id,
            rect,
            scale,
            active,
        }
    }
    /// Anchor point of an edge/corner on the node itself, used by gesture
    /// tests to start a drag from the grabbed edge.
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
        camera: &pg_model::Camera,
        viewport: Size2D,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(handle) = self.active else {
            return;
        };
        let center = handle.position(self.rect, 0.);
        let pos = camera.world_to_screen(center, viewport);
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
        crate::paint::label(&text, point(x, y), cx.theme().foreground, window, cx);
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
