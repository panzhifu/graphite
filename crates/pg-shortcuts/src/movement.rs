use std::collections::BTreeSet;

use pg_geometry::Vector2D;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MovementKeys {
    pressed: BTreeSet<char>,
}

impl MovementKeys {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn press(&mut self, key: char) {
        if is_movement_key(key) {
            self.pressed.insert(key.to_ascii_lowercase());
        }
    }

    pub fn release(&mut self, key: char) {
        self.pressed.remove(&key.to_ascii_lowercase());
    }

    pub fn clear(&mut self) {
        self.pressed.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.pressed.is_empty()
    }

    pub fn screen_delta(&self, speed: f32) -> Vector2D {
        if !speed.is_finite() || speed <= 0.0 {
            return Vector2D::ZERO;
        }

        let mut dx = 0.0;
        let mut dy = 0.0;

        if self.pressed.contains(&'w') {
            dy += speed;
        }
        if self.pressed.contains(&'s') {
            dy -= speed;
        }
        if self.pressed.contains(&'a') {
            dx += speed;
        }
        if self.pressed.contains(&'d') {
            dx -= speed;
        }

        Vector2D::new(dx, dy).normalize() * speed
    }
}

pub fn is_movement_key(key: char) -> bool {
    matches!(key.to_ascii_lowercase(), 'w' | 'a' | 's' | 'd')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_and_release_track_movement_keys() {
        let mut keys = MovementKeys::new();

        keys.press('W');
        assert!(!keys.is_empty());

        keys.release('w');
        assert!(keys.is_empty());
    }

    #[test]
    fn non_movement_keys_are_ignored() {
        let mut keys = MovementKeys::new();

        keys.press('x');

        assert!(keys.is_empty());
        assert_eq!(keys.screen_delta(10.0), Vector2D::ZERO);
    }

    #[test]
    fn w_moves_camera_up() {
        let mut keys = MovementKeys::new();
        keys.press('w');

        assert_eq!(keys.screen_delta(10.0), Vector2D::new(0.0, 10.0));
    }

    #[test]
    fn d_moves_camera_right() {
        let mut keys = MovementKeys::new();
        keys.press('d');

        assert_eq!(keys.screen_delta(10.0), Vector2D::new(-10.0, 0.0));
    }

    #[test]
    fn diagonal_movement_keeps_constant_speed() {
        let mut keys = MovementKeys::new();
        keys.press('w');
        keys.press('d');

        let delta = keys.screen_delta(10.0);
        assert!((delta.length() - 10.0).abs() < 1e-6);
    }
}
