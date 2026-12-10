use gpui_kit::*;
use pg_camera::Camera;
use pg_config::Theme;
use pg_geometry::{Point2D, Rect, Size2D};
use pg_model::{Graph, NodeId};

const BASE_GRID_STEP: f32 = 40.0;
const MIN_GRID_SCREEN_STEP: f32 = 8.0;
const MAX_GRID_SCREEN_STEP: f32 = 80.0;

struct CanvasColors {
    background: Hsla,
    dot: Hsla,
    axis: Hsla,
    edge: Hsla,
    draft_edge: Hsla,
    node_border: Hsla,
    node_selected: Hsla,
    node_fill: Hsla,
    text: Hsla,
}

fn colors(theme: Theme) -> CanvasColors {
    match theme {
        Theme::Light => CanvasColors {
            background: hsla(0.0, 0.0, 0.985, 1.0),
            dot: hsla(220.0, 0.08, 0.52, 0.38),
            axis: hsla(150.0, 0.55, 0.42, 0.75),
            edge: hsla(150.0, 0.55, 0.35, 0.95),
            draft_edge: hsla(200.0, 0.80, 0.42, 0.95),
            node_border: hsla(150.0, 0.55, 0.42, 1.0),
            node_selected: hsla(150.0, 0.75, 0.38, 1.0),
            node_fill: hsla(0.0, 0.0, 1.0, 1.0),
            text: hsla(220.0, 0.12, 0.12, 1.0),
        },
        Theme::Dark => CanvasColors {
            background: hsla(220.0, 0.14, 0.10, 1.0),
            dot: hsla(220.0, 0.08, 0.62, 0.28),
            axis: hsla(150.0, 0.50, 0.62, 0.60),
            edge: hsla(150.0, 0.45, 0.60, 0.90),
            draft_edge: hsla(200.0, 0.75, 0.68, 0.95),
            node_border: hsla(150.0, 0.45, 0.55, 1.0),
            node_selected: hsla(150.0, 0.75, 0.62, 1.0),
            node_fill: hsla(220.0, 0.14, 0.16, 1.0),
            text: hsla(0.0, 0.0, 0.92, 1.0),
        },
    }
}

pub fn grid_world_step(scale: f32) -> f32 {
    if !scale.is_finite() || scale <= 0.0 {
        return BASE_GRID_STEP;
    }

    let mut step = BASE_GRID_STEP;
    for _ in 0..32 {
        if step * scale < MIN_GRID_SCREEN_STEP {
            step *= 2.0;
        } else if step * scale > MAX_GRID_SCREEN_STEP {
            step /= 2.0;
        } else {
            break;
        }
    }
    step
}

fn window_point(origin: Point<Pixels>, view: Point2D) -> Point<Pixels> {
    point(origin.x + px(view.x), origin.y + px(view.y))
}

fn window_rect(origin: Point<Pixels>, rect: Rect, camera: &Camera) -> Bounds<Pixels> {
    let top_left = camera.world_to_view(Point2D::new(rect.left(), rect.top()));
    let bottom_right = camera.world_to_view(Point2D::new(rect.right(), rect.bottom()));

    Bounds::new(
        window_point(origin, top_left),
        size(
            px((bottom_right.x - top_left.x).max(1.0)),
            px((bottom_right.y - top_left.y).max(1.0)),
        ),
    )
}

pub fn graph_view(
    camera: &Camera,
    graph: &Graph,
    selected_node: Option<NodeId>,
    editing_node: Option<NodeId>,
    theme: Theme,
    draft_edge: Option<(NodeId, Point2D)>,
) -> AnyElement {
    let render_camera = camera.clone();
    let render_graph = graph.clone();

    let mut container = div().relative().size_full().child(
        canvas(
            move |_bounds: Bounds<Pixels>, _window: &mut Window, _cx: &mut App| {
                (render_camera, render_graph, theme, draft_edge)
            },
            move |bounds: Bounds<Pixels>,
                  (camera, graph, theme, draft_edge): (
                Camera,
                Graph,
                Theme,
                Option<(NodeId, Point2D)>,
            ),
                  window,
                  _cx| {
                let palette = colors(theme);
                window.paint_quad(fill(bounds, palette.background));

                let view_width = bounds.size.width.as_f32();
                let view_height = bounds.size.height.as_f32();
                let world_left = camera.view_to_world(Point2D::new(0.0, 0.0)).x;
                let world_top = camera.view_to_world(Point2D::new(0.0, 0.0)).y;
                let world_right = camera.view_to_world(Point2D::new(view_width, 0.0)).x;
                let world_bottom = camera.view_to_world(Point2D::new(0.0, view_height)).y;

                let step = grid_world_step(camera.scale());
                let start_x = (world_left / step).floor() * step;
                let start_y = (world_top / step).floor() * step;

                let mut world_x = start_x;
                while world_x <= world_right {
                    let mut world_y = start_y;
                    while world_y <= world_bottom {
                        let view = camera.world_to_view(Point2D::new(world_x, world_y));
                        let is_axis = world_x.abs() < 1e-6 || world_y.abs() < 1e-6;
                        let dot_size = if is_axis { px(3.0) } else { px(2.0) };
                        let dot_origin = point(
                            bounds.origin.x + px(view.x) - dot_size / 2.0,
                            bounds.origin.y + px(view.y) - dot_size / 2.0,
                        );
                        let color = if is_axis { palette.axis } else { palette.dot };
                        window.paint_quad(fill(
                            Bounds::new(dot_origin, size(dot_size, dot_size)),
                            color,
                        ));
                        world_y += step;
                    }
                    world_x += step;
                }

                for edge in graph.edges() {
                    let Some(from) = graph.node(edge.from) else {
                        continue;
                    };
                    let Some(to) = graph.node(edge.to) else {
                        continue;
                    };

                    let start = camera.world_to_view(from.rect().center());
                    let end = camera.world_to_view(to.rect().center());
                    let mut builder = PathBuilder::stroke(px(2.0));
                    builder.move_to(window_point(bounds.origin, start));
                    builder.line_to(window_point(bounds.origin, end));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, palette.edge);
                    }
                }

                if let Some((from_id, end_world)) = draft_edge
                    && let Some(from) = graph.node(from_id)
                {
                    let start = camera.world_to_view(from.rect().center());
                    let end = camera.world_to_view(end_world);
                    let mut builder = PathBuilder::stroke(px(2.0));
                    builder.move_to(window_point(bounds.origin, start));
                    builder.line_to(window_point(bounds.origin, end));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, palette.draft_edge);
                    }

                    let dot_size = px(6.0);
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                bounds.origin.x + px(end.x) - dot_size / 2.0,
                                bounds.origin.y + px(end.y) - dot_size / 2.0,
                            ),
                            size(dot_size, dot_size),
                        ),
                        palette.draft_edge,
                    ));
                }

                for node in graph.nodes() {
                    let is_selected = Some(node.id) == selected_node;
                    let bounds = window_rect(bounds.origin, node.rect(), &camera);
                    let border_color = if is_selected {
                        palette.node_selected
                    } else {
                        palette.node_border
                    };
                    let inset = if is_selected { px(3.0) } else { px(1.0) };

                    window.paint_quad(fill(bounds, border_color));
                    let inner = Bounds::new(
                        point(bounds.origin.x + inset, bounds.origin.y + inset),
                        size(
                            (bounds.size.width - inset * 2.0).max(px(1.0)),
                            (bounds.size.height - inset * 2.0).max(px(1.0)),
                        ),
                    );
                    window.paint_quad(fill(inner, palette.node_fill));
                }
            },
        )
        .size_full(),
    );

    let viewport = Rect::new(Point2D::ORIGIN, camera.viewport_size());
    let text_color = colors(theme).text;

    for node in graph.nodes() {
        if Some(node.id) == editing_node {
            continue;
        }

        let view = camera.world_to_view(Point2D::new(node.position.x, node.position.y));
        let width = (node.size.width * camera.scale()).max(1.0);
        let height = (node.size.height * camera.scale()).max(1.0);
        let node_view_rect = Rect::new(view, Size2D::new(width, height));

        if !node_view_rect.intersects(viewport) {
            continue;
        }

        container = container.child(
            div()
                .absolute()
                .left(px(view.x))
                .top(px(view.y))
                .w(px(width))
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .text_color(text_color)
                .child(node.text().to_owned()),
        );
    }

    container.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{BASE_GRID_STEP, MAX_GRID_SCREEN_STEP, MIN_GRID_SCREEN_STEP, grid_world_step};

    #[test]
    fn grid_step_adapts_to_scale() {
        assert!(grid_world_step(0.05) >= BASE_GRID_STEP);
        assert!(grid_world_step(8.0) <= BASE_GRID_STEP);
    }

    #[test]
    fn grid_step_keeps_screen_spacing_in_range() {
        for scale in [0.05, 0.25, 1.0, 4.0, 8.0] {
            let screen_step = grid_world_step(scale) * scale;
            assert!(screen_step >= MIN_GRID_SCREEN_STEP - 1e-6);
            assert!(screen_step <= MAX_GRID_SCREEN_STEP + 1e-6);
        }
    }

    #[test]
    fn invalid_scale_uses_base_step() {
        assert_eq!(grid_world_step(0.0), BASE_GRID_STEP);
        assert_eq!(grid_world_step(f32::NAN), BASE_GRID_STEP);
    }
}
