//! Deterministic 2D camera built on fixed-point arithmetic.
//!
//! The camera maps world coordinates to screen coordinates for a viewport.
//! All math is integer-based so panning and zooming are byte-for-byte
//! reproducible across machines.

use serde::{Deserialize, Serialize};

use crate::{Fixed, Point2D, Rect, Size2D, Vector2D};

pub const DEFAULT_SCALE: f64 = 1.0;
pub const MIN_SCALE: f64 = 0.05;
pub const MAX_SCALE: f64 = 8.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Camera {
    /// World-space point at the center of the viewport.
    pub center: Point2D,
    /// Screen pixels per world unit.
    pub scale: Fixed,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            center: Point2D::ORIGIN,
            scale: Fixed::from_f64(DEFAULT_SCALE),
        }
    }
}

impl Camera {
    pub fn new(center: Point2D, scale: Fixed) -> Option<Self> {
        let min = Fixed::from_f64(MIN_SCALE);
        let max = Fixed::from_f64(MAX_SCALE);
        if scale < min || scale > max {
            return None;
        }
        Some(Self { center, scale })
    }

    pub fn set_scale(&mut self, scale: Fixed) {
        let min = Fixed::from_f64(MIN_SCALE);
        let max = Fixed::from_f64(MAX_SCALE);
        if scale > Fixed::ZERO {
            self.scale = scale.clamp(min, max);
        }
    }

    pub fn world_to_screen(&self, world: Point2D, viewport: Size2D) -> Point2D {
        let half = Point2D::new(
            viewport.width / Fixed::from_f64(2.0),
            viewport.height / Fixed::from_f64(2.0),
        );
        // Note: Point2D's `Sub` is `self.vector_to(rhs)` (rhs - self), which is
        // deliberately reversed here; construct the delta explicitly instead.
        let delta = Vector2D::new(world.x - self.center.x, world.y - self.center.y);
        Point2D::new(delta.x * self.scale + half.x, delta.y * self.scale + half.y)
    }

    pub fn screen_to_world(&self, screen: Point2D, viewport: Size2D) -> Point2D {
        let half = Point2D::new(
            viewport.width / Fixed::from_f64(2.0),
            viewport.height / Fixed::from_f64(2.0),
        );
        let delta = Vector2D::new(screen.x - half.x, screen.y - half.y);
        Point2D::new(
            delta.x / self.scale + self.center.x,
            delta.y / self.scale + self.center.y,
        )
    }

    /// Pan by a delta measured in screen pixels.
    pub fn pan_by_screen_delta(&mut self, delta: Vector2D) {
        self.center = Point2D::new(
            self.center.x - delta.x / self.scale,
            self.center.y - delta.y / self.scale,
        );
    }

    /// Zoom by a multiplicative factor, keeping the world point under
    /// `screen` fixed in place.
    pub fn zoom_at_screen(&mut self, screen: Point2D, factor: Fixed, viewport: Size2D) {
        if factor <= Fixed::ZERO {
            return;
        }
        let world_before = self.screen_to_world(screen, viewport);
        self.set_scale(self.scale * factor);
        let world_after = self.screen_to_world(screen, viewport);
        self.center = Point2D::new(
            self.center.x + world_before.x - world_after.x,
            self.center.y + world_before.y - world_after.y,
        );
    }

    /// World-space rectangle currently visible in the viewport.
    pub fn visible_world_rect(&self, viewport: Size2D) -> Rect {
        let size = Size2D::new(viewport.width / self.scale, viewport.height / self.scale);
        Rect::new(
            Point2D::new(
                self.center.x - size.width / Fixed::from_f64(2.0),
                self.center.y - size.height / Fixed::from_f64(2.0),
            ),
            size,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport() -> Size2D {
        Size2D::from_f64(800.0, 600.0)
    }

    #[test]
    fn default_camera_maps_origin_to_viewport_center() {
        let camera = Camera::default();
        let screen = camera.world_to_screen(Point2D::ORIGIN, viewport());
        assert_eq!(screen, Point2D::from_f64(400.0, 300.0));
    }

    #[test]
    fn positive_world_coordinates_map_to_right_and_down() {
        // Regression guard: Point2D's `Sub` is reversed (`rhs - self`), so the
        // delta must be constructed explicitly. Getting this wrong mirrors the
        // whole scene and makes projected rectangles collapse to zero size.
        let camera = Camera::default();
        let center = camera.world_to_screen(Point2D::ORIGIN, viewport());
        let right = camera.world_to_screen(Point2D::from_f64(100.0, 100.0), viewport());
        assert!(right.x.to_f64() > center.x.to_f64());
        assert!(right.y.to_f64() > center.y.to_f64());
        assert_eq!(right, Point2D::from_f64(500.0, 400.0));
    }

    #[test]
    fn world_screen_round_trip() {
        let camera = Camera::new(Point2D::from_f64(100.0, 50.0), Fixed::from_f64(2.0)).unwrap();
        let world = Point2D::from_f64(130.0, 20.0);
        let screen = camera.world_to_screen(world, viewport());
        let back = camera.screen_to_world(screen, viewport());
        // Fixed-point division truncates to 1e-6; allow a tiny tolerance.
        assert!((back.x.to_f64() - world.x.to_f64()).abs() < 1e-5);
        assert!((back.y.to_f64() - world.y.to_f64()).abs() < 1e-5);
    }

    #[test]
    fn zoom_keeps_point_under_cursor_fixed() {
        let mut camera = Camera::default();
        let screen = Point2D::from_f64(640.0, 120.0);
        let before = camera.screen_to_world(screen, viewport());
        camera.zoom_at_screen(screen, Fixed::from_f64(1.5), viewport());
        let after = camera.screen_to_world(screen, viewport());
        assert!((after.x.to_f64() - before.x.to_f64()).abs() < 1e-4);
        assert!((after.y.to_f64() - before.y.to_f64()).abs() < 1e-4);
    }

    #[test]
    fn pan_moves_center_in_world_units() {
        let mut camera = Camera::new(Point2D::ORIGIN, Fixed::from_f64(2.0)).unwrap();
        camera.pan_by_screen_delta(Vector2D::from_f64(100.0, -40.0));
        assert_eq!(camera.center, Point2D::from_f64(-50.0, 20.0));
    }

    #[test]
    fn scale_is_clamped() {
        let mut camera = Camera::default();
        camera.set_scale(Fixed::from_f64(100.0));
        assert_eq!(camera.scale, Fixed::from_f64(MAX_SCALE));
        camera.set_scale(Fixed::from_f64(0.001));
        assert_eq!(camera.scale, Fixed::from_f64(MIN_SCALE));
        assert!(Camera::new(Point2D::ORIGIN, Fixed::from_f64(0.001)).is_none());
    }

    #[test]
    fn visible_rect_matches_viewport_and_center() {
        let camera = Camera::new(Point2D::from_f64(10.0, 20.0), Fixed::from_f64(2.0)).unwrap();
        let rect = camera.visible_world_rect(viewport());
        assert_eq!(rect.size, Size2D::from_f64(400.0, 300.0));
        assert_eq!(rect.origin, Point2D::from_f64(-190.0, -130.0));
    }
}
