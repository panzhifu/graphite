use crate::app_state::AppState;
use gpui_kit::ScrollDelta;
use pg_model::{Fixed, Size2D};

fn wheel_factor(delta: ScrollDelta) -> Option<f64> {
    // Windows normally sends three lines per detent. Preserve fractional
    // trackpad motion and use reciprocal factors for opposite directions.
    let steps = match delta {
        ScrollDelta::Lines(d) => f64::from(d.y) / 3.,
        ScrollDelta::Pixels(d) => f64::from(d.y.as_f32()) / 48.,
    };
    if !steps.is_finite() || steps == 0. {
        return None;
    }
    Some(1.1_f64.powf(steps.clamp(-8., 8.)))
}

impl AppState {
    pub(crate) fn scroll_zoom(&mut self, delta: ScrollDelta, pointer: (f32, f32)) -> bool {
        let Some(factor) = wheel_factor(delta) else {
            return false;
        };
        let direction = if self.preferences.reverse_zoom {
            -1.
        } else {
            1.
        };
        let factor =
            factor.powf(direction * f64::from(self.preferences.sensitivity.clamp(10, 300)) / 100.);
        self.camera.zoom_at_screen(
            self.canvas_point(pointer.0, pointer.1),
            Fixed::from_f64(factor),
            Size2D::from_f64(self.viewport.0 as f64, self.viewport.1 as f64),
        );
        let anchor = self.screen_to_world(pointer.0, pointer.1);
        self.cursor_world = (anchor.x.to_f64(), anchor.y.to_f64());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::tests::test_state;
    use gpui_kit::{point, px};
    use pg_model::Point2D;

    #[test]
    fn up_zooms_in_down_zooms_out_at_pointer_with_docks() {
        let mut s = test_state();
        s.set_canvas_origin(223., 53.);
        s.set_viewport(920., 640.);
        s.camera.center = Point2D::from_f64(-432., 124.);
        let anchor = s.screen_to_world(417., 241.);
        let wheel = |y| ScrollDelta::Lines(point(0., y));
        assert!(s.scroll_zoom(wheel(3.), (417., 241.)));
        assert!(s.camera.scale > Fixed::ONE);
        assert_eq!(s.screen_to_world(417., 241.), anchor);
        s.scroll_zoom(wheel(-3.), (417., 241.));
        assert!((s.camera.scale.to_f64() - 1.).abs() < 0.000002);
        assert_eq!(s.screen_to_world(417., 241.), anchor);
        s.scroll_zoom(wheel(-3.), (417., 241.));
        assert!(s.camera.scale < Fixed::ONE);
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
