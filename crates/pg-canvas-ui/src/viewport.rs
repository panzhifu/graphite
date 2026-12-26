use gpui_kit::ScrollDelta;
use pg_model::{Camera, Fixed, Point2D, Rect, Size2D};

fn wheel_factor(delta: ScrollDelta) -> Option<f64> {
    // Windows normally sends three lines per detent. Preserve fractional
    // trackpad motion and use reciprocal factors for opposite directions.
    let steps = match delta {
        ScrollDelta::Lines(d) => f64::from(d.y) / 3.,
        ScrollDelta::Pixels(d) => f64::from(d.y.as_f32()) / 48.,
        // One page is several wheel detents; keep the same reciprocal factor
        // semantics so page-up/page-down zoom in opposite directions.
        ScrollDelta::Pages(d) => f64::from(d.y) * 5.,
    };
    if !steps.is_finite() || steps == 0. {
        return None;
    }
    Some(1.1_f64.powf(steps.clamp(-8., 8.)))
}

pub fn fit_to_content(
    camera: &mut Camera,
    viewport: (f32, f32),
    visible: impl IntoIterator<Item = Rect>,
) {
    let mut nodes = visible.into_iter().map(|r| {
        (
            r.min().x.to_f64(),
            r.min().y.to_f64(),
            r.max().x.to_f64(),
            r.max().y.to_f64(),
        )
    });
    let Some(first) = nodes.next() else {
        camera.center = Point2D::ORIGIN;
        camera.set_scale(Fixed::ONE);
        return;
    };
    let (min_x, min_y, max_x, max_y) = nodes.fold(first, |bounds, (x0, y0, x1, y1)| {
        (
            bounds.0.min(x0),
            bounds.1.min(y0),
            bounds.2.max(x1),
            bounds.3.max(y1),
        )
    });
    let margin = 40.0;
    let content_w = (max_x - min_x + margin * 2.0).max(1.0);
    let content_h = (max_y - min_y + margin * 2.0).max(1.0);
    let scale_x = f64::from(viewport.0) / content_w;
    let scale_y = f64::from(viewport.1) / content_h;
    camera.set_scale(Fixed::from_f64(scale_x.min(scale_y).min(1.0)));
    camera.center = Point2D::from_f64((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
}

pub fn scroll_zoom(
    camera: &mut Camera,
    viewport: (f32, f32),
    pointer: Point2D,
    delta: ScrollDelta,
    reverse_zoom: bool,
    sensitivity: u32,
) -> Option<Point2D> {
    let factor = wheel_factor(delta)?;
    let direction = if reverse_zoom { -1. } else { 1. };
    let factor = factor.powf(direction * f64::from(sensitivity.clamp(10, 300)) / 100.);
    camera.zoom_at_screen(
        pointer,
        Fixed::from_f64(factor),
        Size2D::from_f64(viewport.0 as f64, viewport.1 as f64),
    );
    Some(camera.screen_to_world(
        pointer,
        Size2D::from_f64(viewport.0 as f64, viewport.1 as f64),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px};
    #[test]
    fn fits_supplied_world_bounds_and_resets_empty_view() {
        let mut camera = Camera::default();
        fit_to_content(
            &mut camera,
            (240., 500.),
            [Rect::new(
                Point2D::from_f64(-40., 10.),
                Size2D::from_f64(400., 40.),
            )],
        );
        assert_eq!(camera.center, Point2D::from_f64(160., 30.));
        assert_eq!(camera.scale, Fixed::from_f64(0.5));
        fit_to_content(&mut camera, (240., 500.), []);
        assert_eq!(camera.center, Point2D::ORIGIN);
        assert_eq!(camera.scale, Fixed::ONE);
    }
    #[test]
    fn trackpad_is_proportional_and_horizontal_scroll_is_ignored() {
        let pixels = |y| ScrollDelta::Pixels(point(px(1.), px(y)));
        let small = wheel_factor(pixels(2.)).unwrap();
        let big = wheel_factor(pixels(24.)).unwrap();
        assert!(1. < small && small < big);
        assert!((big * wheel_factor(pixels(-24.)).unwrap() - 1.).abs() < 1e-9);
        assert_eq!(wheel_factor(pixels(0.)), None);
    }
}
