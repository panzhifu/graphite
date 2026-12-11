use gpui_kit::*;
use pg_geometry::Point2D;
use pg_shortcuts::is_movement_key;

pub(crate) const TITLE_ROW_HEIGHT: f32 = 32.0;

pub(crate) fn canvas_position(position: Point<Pixels>, origin: Point2D) -> Point2D {
    Point2D::new(
        position.x.as_f32() - origin.x,
        position.y.as_f32() - origin.y,
    )
}

pub(crate) fn movement_key(key: &str) -> Option<char> {
    key.chars()
        .next()
        .filter(|key| is_movement_key(*key))
        .map(|key| key.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px};
    use pg_camera::Camera;
    use pg_geometry::{Point2D, Size2D};

    use super::canvas_position;

    #[test]
    fn canvas_position_uses_the_canvas_origin() {
        let window_position = point(px(400.0), px(300.0));
        let canvas_origin = Point2D::new(280.0, 68.0);

        assert_eq!(
            canvas_position(window_position, canvas_origin),
            Point2D::new(120.0, 232.0)
        );
    }

    #[test]
    fn click_round_trips_through_the_canvas_camera() {
        let canvas_origin = Point2D::new(280.0, 68.0);
        let canvas_size = Size2D::new(260.0, 500.0);
        let window_position = point(px(400.0), px(300.0));

        let mut camera = Camera::new();
        camera.set_viewport(canvas_size);

        let local = canvas_position(window_position, canvas_origin);
        let world = camera.view_to_world(local);
        let rendered = camera.world_to_view(world);

        assert!((rendered.x - local.x).abs() < 1e-4);
        assert!((rendered.y - local.y).abs() < 1e-4);
        assert!((canvas_origin.x + rendered.x - window_position.x.as_f32()).abs() < 1e-4);
        assert!((canvas_origin.y + rendered.y - window_position.y.as_f32()).abs() < 1e-4);
    }
}
