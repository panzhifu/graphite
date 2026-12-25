//! Paint alignment guides produced by smart snapping.

use gpui_kit::{App, Bounds, Pixels, Window, fill, point, px, size};
use pg_interaction::GuideAxis;

use super::CanvasSnapshot;

pub(super) fn paint_guides(
    bounds: Bounds<Pixels>,
    snapshot: &CanvasSnapshot,
    window: &mut Window,
    _cx: &mut App,
) {
    let color = gpui_kit::hsla(1.0, 0.45, 0.35, 0.9);
    let viewport = pg_model::Size2D::from_f64(
        bounds.size.width.as_f32() as f64,
        bounds.size.height.as_f32() as f64,
    );
    for guide in &snapshot.snap_guides {
        let line = match guide.axis {
            GuideAxis::Vertical => {
                let top = snapshot
                    .camera
                    .world_to_screen(pg_model::Point2D::new(guide.position, guide.from), viewport);
                let bottom = snapshot
                    .camera
                    .world_to_screen(pg_model::Point2D::new(guide.position, guide.to), viewport);
                Bounds::new(
                    point(
                        bounds.origin.x + px(top.x.to_f32()),
                        bounds.origin.y + px(top.y.to_f32()),
                    ),
                    size(px(1.0), px((bottom.y - top.y).to_f32().abs().max(1.0))),
                )
            }
            GuideAxis::Horizontal => {
                let left = snapshot
                    .camera
                    .world_to_screen(pg_model::Point2D::new(guide.from, guide.position), viewport);
                let right = snapshot
                    .camera
                    .world_to_screen(pg_model::Point2D::new(guide.to, guide.position), viewport);
                Bounds::new(
                    point(
                        bounds.origin.x + px(left.x.to_f32()),
                        bounds.origin.y + px(left.y.to_f32()),
                    ),
                    size(px((right.x - left.x).to_f32().abs().max(1.0)), px(1.0)),
                )
            }
        };
        window.paint_quad(fill(line, color));
    }
}
