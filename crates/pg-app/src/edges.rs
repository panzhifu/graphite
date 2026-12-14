//! Edge rendering: bezier curves with arrow heads drawn beneath the nodes.

use gpui_kit::{Bounds, Hsla, PathBuilder, Pixels, Window, point, px};
use pg_model::Size2D;

use crate::canvas_view::CanvasSnapshot;

/// Draw a bezier curve with an arrow head for each edge, beneath the nodes.
/// Anchors are the centre of each node's world bounds.
pub(super) fn paint_edges(
    bounds: Bounds<Pixels>,
    snapshot: &CanvasSnapshot,
    viewport: Size2D,
    stroke_color: Hsla,
    window: &mut Window,
) {
    let doc = &snapshot.document;
    for (_, edge) in doc.edges().iter() {
        let (Some(from), Some(to)) = (
            pg_model::compute_world_bounds(edge.source, doc.nodes()),
            pg_model::compute_world_bounds(edge.target, doc.nodes()),
        ) else {
            continue;
        };
        let a = snapshot
            .camera
            .world_to_screen(from.rect.center(), viewport);
        let b = snapshot.camera.world_to_screen(to.rect.center(), viewport);
        let start = point(
            bounds.origin.x + px(a.x.to_f32()),
            bounds.origin.y + px(a.y.to_f32()),
        );
        let end = point(
            bounds.origin.x + px(b.x.to_f32()),
            bounds.origin.y + px(b.y.to_f32()),
        );

        let mut path = PathBuilder::stroke(px(2.0));
        path.move_to(start);
        // Horizontal control points give a smooth S-curve between nodes.
        let dx = (end.x - start.x) * 0.5;
        path.cubic_bezier_to(point(start.x + dx, start.y), point(end.x - dx, end.y), end);
        if let Ok(path) = path.build() {
            window.paint_path(path, stroke_color);
        }

        // Arrow head at the target end, pointing along the curve direction.
        let dir = end - start;
        let len = (dir.x.as_f32().powi(2) + dir.y.as_f32().powi(2)).sqrt();
        if len > 1.0 {
            let ux = dir.x.as_f32() / len;
            let uy = dir.y.as_f32() / len;
            let arrow = px(10.0);
            let spread = 0.45_f32;
            let mut head = PathBuilder::fill();
            head.move_to(end);
            head.line_to(point(
                end.x - arrow * (ux * (1.0 - spread) - uy * spread),
                end.y - arrow * (uy * (1.0 - spread) + ux * spread),
            ));
            head.line_to(point(
                end.x - arrow * (ux * (1.0 - spread) + uy * spread),
                end.y - arrow * (uy * (1.0 - spread) - ux * spread),
            ));
            head.close();
            if let Ok(head) = head.build() {
                window.paint_path(head, stroke_color);
            }
        }
    }
}
