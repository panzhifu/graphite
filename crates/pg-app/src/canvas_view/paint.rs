use super::CanvasSnapshot;
use gpui_kit::{
    App, Bounds, Hsla, Pixels, SharedString, TextRun, Window, component::ActiveTheme, fill, point,
    px, size,
};
use pg_model::Camera;

pub(super) fn paint_canvas(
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
    let foreground = theme.foreground;
    let grid_color = theme.border.alpha(0.9);
    window.paint_quad(fill(bounds, background));

    if snapshot.grid_visible {
        paint_grid(bounds, &snapshot.camera, grid_color, window);
    }

    let viewport = pg_model::Size2D::from_f64(width as f64, height as f64);
    // Draw edges beneath nodes.
    crate::edges::paint_edges(bounds, snapshot, viewport, window, cx);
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
        let zoom = snapshot.camera.scale.to_f32();
        let selected = snapshot.selection.contains(node.id);
        let radius = match &node.descriptor {
            pg_model::RenderDescriptor::Hidden => continue,
            pg_model::RenderDescriptor::Rect { corner_radius, .. } => *corner_radius as f32,
            _ => 10.,
        };
        if selected {
            let ring = node_bounds.dilate(px(3.));
            let accent = crate::edges::BLUE;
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
        if !crate::node_ui::paint(node.id, node_bounds, snapshot, window, cx) {
            crate::node_paint::paint_node(
                &node.descriptor,
                snapshot.document.nodes().get(node.id),
                node_bounds,
                &snapshot.document,
                snapshot.camera.scale.to_f32(),
                window,
                cx,
            );
            if matches!(
                node.descriptor,
                pg_model::RenderDescriptor::Rect { .. }
                    | pg_model::RenderDescriptor::Ellipse { .. }
            ) && let Some(shape) = snapshot.document.nodes().get(node.id)
            {
                let text = crate::node_paint::shape_text(&snapshot.document, node.id, shape);
                if !text.is_empty() {
                    let style = pg_model::resolve_style_from_attributes(&shape.attributes);
                    crate::node_paint::paint_label(
                        text,
                        node_bounds,
                        zoom,
                        snapshot.font.resolve(&style),
                        style.text_color,
                        window,
                        cx,
                    );
                }
            }
        }
        if snapshot.document.is_branch_collapsed(node.id) {
            label(
                "+",
                point(origin.x + node_size.width - px(11.), origin.y - px(6.)),
                foreground,
                window,
                cx,
            );
        }
        if snapshot.wire_preview.cut_nodes.contains(&node.id) {
            let red = crate::edges::RED;
            window.paint_quad(
                fill(node_bounds, red.alpha(0.22))
                    .border_widths(px(2.))
                    .border_color(red),
            );
        }
    }
    if !snapshot.snap_guides.is_empty() {
        super::guides::paint_guides(bounds, snapshot, window, cx);
    }
    if let Some((rect, shape)) = &snapshot.creation {
        crate::node_paint::paint_preview(*rect, shape, bounds, snapshot, viewport, window, cx);
    }
    crate::edges::paint_ports(bounds, snapshot, viewport, window, cx);
    if let Some(handles) = snapshot.handles {
        handles.paint(bounds, snapshot, viewport, window, cx);
    }
    crate::node_ui::paint_menu(bounds, snapshot, viewport, window, cx);
    if let Some(menu) = snapshot.context_menu.as_ref() {
        crate::context_menu::paint(
            menu,
            bounds,
            snapshot.context_menu_hovered,
            &snapshot.plugins,
            window,
            cx,
        );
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

pub(crate) fn label(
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
