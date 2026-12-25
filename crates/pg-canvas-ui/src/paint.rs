use gpui_kit::{
    App, Bounds, Hsla, Pixels, SharedString, TextRun, Window, component::ActiveTheme, fill, point,
    px, size,
};
use pg_model::Camera;

use pg_interaction::GuideAxis;
pub fn paint_guides(
    bounds: Bounds<Pixels>,
    camera: &Camera,
    guides: &[pg_interaction::SnapGuide],
    window: &mut Window,
) {
    let color = gpui_kit::hsla(1.0, 0.45, 0.35, 0.9);
    let viewport = pg_model::Size2D::from_f64(
        bounds.size.width.as_f32() as f64,
        bounds.size.height.as_f32() as f64,
    );
    for guide in guides {
        let line = match guide.axis {
            GuideAxis::Vertical => {
                let top = camera
                    .world_to_screen(pg_model::Point2D::new(guide.position, guide.from), viewport);
                let bottom = camera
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
                let left = camera
                    .world_to_screen(pg_model::Point2D::new(guide.from, guide.position), viewport);
                let right = camera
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
pub fn selection_ring(
    node_bounds: Bounds<Pixels>,
    accent: Hsla,
    radius: f32,
    zoom: f32,
    window: &mut Window,
) {
    let ring = node_bounds.dilate(px(3.));

    window.paint_quad(
        fill(ring.dilate(px(3.)), accent.alpha(0.1)).corner_radii(px(radius * zoom + 6.)),
    );
    window.paint_quad(
        fill(ring, gpui_kit::transparent_black())
            .border_color(accent)
            .border_widths(px(1.75))
            .corner_radii(px(radius * zoom + 3.)),
    );
}
/// A 20-unit dot grid that scales with the camera.
pub fn paint_grid(bounds: Bounds<Pixels>, camera: &Camera, color: Hsla, window: &mut Window) {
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

pub fn label(
    text: &str,
    at: gpui_kit::Point<Pixels>,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    if text.is_empty() {
        return;
    }
    let text = text.lines().next().unwrap_or_default();
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line =
        window
            .text_system()
            .shape_line(SharedString::from(text.to_owned()), px(12.), &[run], None);
    let background = cx.theme().colors.background;
    window.paint_quad(
        fill(
            Bounds::new(
                at - point(px(4.), px(2.)),
                size(line.width() + px(8.), px(19.)),
            ),
            background,
        )
        .corner_radii(px(4.)),
    );
    let _ = line.paint(at, px(15.), gpui_kit::TextAlign::Left, None, window, cx);
}

pub fn read_only_placeholder(
    bounds: Bounds<Pixels>,
    text: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let colors = &cx.theme().colors;
    let ink = colors.muted_foreground;
    window.paint_quad(
        fill(bounds, colors.muted)
            .border_color(ink)
            .border_widths(px(1.))
            .corner_radii(px(4.)),
    );
    window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
        label(text, bounds.origin + point(px(8.), px(8.)), ink, window, cx)
    });
}
