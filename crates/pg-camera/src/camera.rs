use pg_geometry::{Point2D, Rect, Size2D, Vector2D};

pub const MIN_SCALE: f32 = 0.05;
pub const MAX_SCALE: f32 = 8.0;
pub const DEFAULT_FIT_PADDING: f32 = 1.2;

#[derive(Debug, Clone, PartialEq)]
pub struct Camera {
    location: Point2D,
    scale: f32,
    target_scale: f32,
    viewport_size: Size2D,
}

impl Default for Camera {
    fn default() -> Self {
        Self::new()
    }
}

impl Camera {
    pub fn new() -> Self {
        Self {
            location: Point2D::ORIGIN,
            scale: 1.0,
            target_scale: 1.0,
            viewport_size: Size2D::ZERO,
        }
    }

    pub fn location(&self) -> Point2D {
        self.location
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn target_scale(&self) -> f32 {
        self.target_scale
    }

    pub fn viewport_size(&self) -> Size2D {
        self.viewport_size
    }

    pub fn restore_state(&mut self, location: Point2D, scale: f32) {
        if !location.is_finite() || !scale.is_finite() || scale <= 0.0 {
            return;
        }
        self.location = location;
        self.scale = scale.clamp(MIN_SCALE, MAX_SCALE);
        self.target_scale = self.scale;
    }

    pub fn set_viewport(&mut self, size: Size2D) {
        if size.is_finite() {
            self.viewport_size = size;
        }
    }

    pub fn world_to_view(&self, world: Point2D) -> Point2D {
        let center = self.viewport_center();
        Point2D::new(
            (world.x - self.location.x) * self.scale + center.x,
            (world.y - self.location.y) * self.scale + center.y,
        )
    }

    pub fn view_to_world(&self, view: Point2D) -> Point2D {
        let center = self.viewport_center();
        Point2D::new(
            (view.x - center.x) / self.scale + self.location.x,
            (view.y - center.y) / self.scale + self.location.y,
        )
    }

    pub fn pan_by_screen_delta(&mut self, delta: Vector2D) {
        if !delta.is_finite() {
            return;
        }
        self.location = self.location - delta / self.scale;
    }

    pub fn zoom_at_screen(&mut self, screen_point: Point2D, factor: f32) {
        if !screen_point.is_finite() || !factor.is_finite() || factor <= 0.0 {
            return;
        }

        let world_before = self.view_to_world(screen_point);
        let new_scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        if new_scale == self.scale {
            self.target_scale = new_scale;
            return;
        }

        self.scale = new_scale;
        self.target_scale = new_scale;

        let world_after = self.view_to_world(screen_point);
        self.location = self.location + (world_before - world_after);
    }

    pub fn zoom_to_fit(&mut self, bounds: Rect) {
        if !bounds.is_finite() || bounds.size.is_empty() {
            return;
        }

        let size = self.viewport_size;
        if size.is_empty() {
            return;
        }

        let padded_width = bounds.size.width * DEFAULT_FIT_PADDING;
        let padded_height = bounds.size.height * DEFAULT_FIT_PADDING;
        let fit_scale = (size.width / padded_width).min(size.height / padded_height);

        self.scale = fit_scale.clamp(MIN_SCALE, MAX_SCALE);
        self.target_scale = self.scale;
        self.location = bounds.center();
    }

    pub fn reset(&mut self) {
        self.location = Point2D::ORIGIN;
        self.scale = 1.0;
        self.target_scale = 1.0;
    }

    fn viewport_center(&self) -> Point2D {
        Point2D::new(
            self.viewport_size.width * 0.5,
            self.viewport_size.height * 0.5,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Camera {
        let mut camera = Camera::new();
        camera.set_viewport(Size2D::new(800.0, 600.0));
        camera
    }

    #[test]
    fn world_to_view_round_trip() {
        let camera = camera();
        let world = Point2D::new(123.0, -45.0);

        let view = camera.world_to_view(world);
        let back = camera.view_to_world(view);

        assert!((back.x - world.x).abs() < 1e-4);
        assert!((back.y - world.y).abs() < 1e-4);
    }

    #[test]
    fn pan_by_screen_delta_moves_location_in_world_space() {
        let mut camera = camera();

        camera.pan_by_screen_delta(Vector2D::new(10.0, 20.0));

        assert_eq!(camera.location(), Point2D::new(-10.0, -20.0));
    }

    #[test]
    fn zoom_at_screen_keeps_world_point_under_cursor() {
        let mut camera = camera();
        let mouse = Point2D::new(200.0, 150.0);
        let world_before = camera.view_to_world(mouse);

        camera.zoom_at_screen(mouse, 2.0);

        let world_after = camera.view_to_world(mouse);
        assert_eq!(camera.scale(), 2.0);
        assert!((world_after.x - world_before.x).abs() < 1e-4);
        assert!((world_after.y - world_before.y).abs() < 1e-4);
    }

    #[test]
    fn zoom_respects_limits() {
        let mut camera = camera();

        camera.zoom_at_screen(Point2D::new(400.0, 300.0), 1000.0);
        assert_eq!(camera.scale(), MAX_SCALE);

        camera.zoom_at_screen(Point2D::new(400.0, 300.0), 0.0001);
        assert_eq!(camera.scale(), MIN_SCALE);
    }

    #[test]
    fn zoom_to_fit_centers_bounds_and_scales() {
        let mut camera = camera();
        let bounds = Rect::new(Point2D::new(0.0, 0.0), Size2D::new(400.0, 200.0));

        camera.zoom_to_fit(bounds);

        assert_eq!(camera.location(), bounds.center());
        assert!((camera.scale() - 800.0 / 480.0).abs() < 1e-4);

        let view_center = camera.world_to_view(bounds.center());
        assert!((view_center.x - 400.0).abs() < 1e-4);
        assert!((view_center.y - 300.0).abs() < 1e-4);
    }

    #[test]
    fn invalid_input_is_ignored() {
        let mut camera = camera();

        camera.zoom_at_screen(Point2D::new(400.0, 300.0), 0.0);
        camera.zoom_at_screen(Point2D::new(f32::NAN, 300.0), 2.0);
        camera.pan_by_screen_delta(Vector2D::new(f32::INFINITY, 0.0));

        assert_eq!(camera.scale(), 1.0);
        assert_eq!(camera.location(), Point2D::ORIGIN);
    }
}
