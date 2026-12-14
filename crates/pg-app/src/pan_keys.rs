//! Keyboard panning state.

/// Screen pixels panned per second while a pan key is held.
pub(crate) const PAN_SPEED: f64 = 600.0;

/// Canvas pan keys (W/A/S/D) that are currently held down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PanKeys {
    pub(crate) up: bool,
    pub(crate) left: bool,
    pub(crate) down: bool,
    pub(crate) right: bool,
}

impl PanKeys {
    /// Record a press or release of `key`, returning whether it is a pan key.
    pub fn set(&mut self, key: &str, pressed: bool) -> bool {
        let direction = match key {
            "w" | "W" => &mut self.up,
            "a" | "A" => &mut self.left,
            "s" | "S" => &mut self.down,
            "d" | "D" => &mut self.right,
            _ => return false,
        };
        *direction = pressed;
        true
    }

    /// Forget every held key.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_idle(&self) -> bool {
        !self.up && !self.left && !self.down && !self.right
    }

    /// Screen-space pan for `seconds` of held keys. Uses the same "grab the
    /// canvas" semantics as middle-drag: pressing W pushes the content up, D
    /// pushes it right. Opposite keys cancel out.
    pub fn delta(&self, seconds: f64) -> pg_model::Vector2D {
        let horizontal = i32::from(self.right) - i32::from(self.left);
        let vertical = i32::from(self.down) - i32::from(self.up);
        pg_model::Vector2D::from_f64(
            f64::from(horizontal) * PAN_SPEED * seconds,
            f64::from(vertical) * PAN_SPEED * seconds,
        )
    }
}
