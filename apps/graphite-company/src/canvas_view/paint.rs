use super::CanvasSnapshot;
use gpui_kit::{App, Bounds, Pixels, Window, component::ActiveTheme, fill, point, px, size};
use pg_canvas_ui::paint::{label, paint_guides, selection_ring};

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
            selection_ring(node_bounds, crate::edges::BLUE, radius, zoom, window);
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

        if snapshot.document.visibility().collapsed.contains(&node.id) {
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
        paint_guides(bounds, &snapshot.camera, &snapshot.snap_guides, window);
    }
    if let Some((rect, shape)) = &snapshot.creation {
        crate::node_paint::paint_preview(*rect, shape, bounds, snapshot, viewport, window, cx);
    }
    crate::edges::paint_ports(bounds, snapshot, viewport, window, cx);
    if let Some(handles) = snapshot.handles {
        handles.paint(bounds, &snapshot.camera, viewport, window, cx);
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

pub(crate) fn paint_grid(
    mut bounds: Bounds<Pixels>,
    camera: &pg_model::Camera,
    color: gpui_kit::Hsla,
    window: &mut Window,
) {
    let step = 20. * camera.scale.to_f32();
    if step < 4. {
        return;
    }
    let viewport = pg_model::Size2D::from_f64(
        bounds.size.width.as_f32().into(),
        bounds.size.height.as_f32().into(),
    );
    let origin = camera.world_to_screen(pg_model::Point2D::ORIGIN, viewport);
    let offset = point(
        px(origin.x.to_f32().rem_euclid(step)),
        px(origin.y.to_f32().rem_euclid(step)),
    );
    bounds.origin += offset;
    bounds.size.width -= offset.x;
    bounds.size.height -= offset.y;
    pg_canvas_ui::paint::paint_grid(bounds, camera, color, window);
}
