use gpui_kit::*;
use pg_geometry::Point2D;
use pg_shortcuts::is_movement_key;

pub(crate) const TITLE_ROW_HEIGHT: f32 = 32.0;

pub(crate) fn pointer_position(position: Point<Pixels>) -> Point2D {
    Point2D::new(
        position.x.as_f32(),
        (position.y.as_f32() - TITLE_ROW_HEIGHT).max(0.0),
    )
}

pub(crate) fn movement_key(key: &str) -> Option<char> {
    key.chars()
        .next()
        .filter(|key| is_movement_key(*key))
        .map(|key| key.to_ascii_lowercase())
}
