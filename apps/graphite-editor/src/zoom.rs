use crate::app_state::AppState;
use gpui_kit::ScrollDelta;
use pg_model::{Fixed, NodeId, Point2D, Size2D};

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

impl AppState {
    /// Fit the canvas content with a margin, up to 100% scale.
    pub fn fit_to_content(&mut self) {
        let mut nodes = self
            .engine
            .nodes()
            .iter()
            .filter(|(key, _)| !self.engine.is_branch_hidden(NodeId::from_u128(**key)))
            .map(|(_, node)| {
                let t = node.transform;
                let x = t.position.x.to_f64();
                let y = t.position.y.to_f64();
                (x, y, x + t.size.width.to_f64(), y + t.size.height.to_f64())
            });
        let Some(first) = nodes.next() else {
            self.camera.center = Point2D::ORIGIN;
            self.camera.set_scale(Fixed::ONE);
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
        let scale_x = f64::from(self.viewport.0) / content_w;
        let scale_y = f64::from(self.viewport.1) / content_h;
        self.camera
            .set_scale(Fixed::from_f64(scale_x.min(scale_y).min(1.0)));
        self.camera.center = Point2D::from_f64((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
    }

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
