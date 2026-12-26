use crate::app_state::AppState;
use gpui_kit::ScrollDelta;
use pg_canvas_ui::viewport;
use pg_model::{NodeId, Rect};

impl AppState {
    pub fn fit_to_content(&mut self) {
        let visible = self
            .engine
            .nodes()
            .iter()
            .filter(|(key, _)| {
                !self
                    .engine
                    .visibility()
                    .hidden
                    .contains(&NodeId::from_u128(**key))
            })
            .map(|(_, n)| Rect::new(n.transform.position, n.transform.size));
        viewport::fit_to_content(&mut self.camera, self.viewport, visible);
    }
    pub(crate) fn scroll_zoom(&mut self, delta: ScrollDelta, pointer: (f32, f32)) -> bool {
        let local = self.canvas_point(pointer.0, pointer.1);
        let Some(anchor) = viewport::scroll_zoom(
            &mut self.camera,
            self.viewport,
            local,
            delta,
            self.preferences.reverse_zoom,
            self.preferences.sensitivity,
        ) else {
            return false;
        };
        self.cursor_world = (anchor.x.to_f64(), anchor.y.to_f64());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::tests::test_state;
    use gpui_kit::point;
    use pg_model::{Fixed, Point2D};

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
}
