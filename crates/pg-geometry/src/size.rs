use serde::{Deserialize, Serialize};

use crate::Fixed;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Size2D {
    pub width: Fixed,
    pub height: Fixed,
}

impl Size2D {
    pub const ZERO: Self = Self::new(Fixed::ZERO, Fixed::ZERO);

    pub const fn new(width: Fixed, height: Fixed) -> Self {
        Self {
            width: Fixed::from_raw(if width.raw() < 0 { 0 } else { width.raw() }),
            height: Fixed::from_raw(if height.raw() < 0 { 0 } else { height.raw() }),
        }
    }

    pub fn from_f64(width: f64, height: f64) -> Self {
        Self::new(Fixed::from_f64(width), Fixed::from_f64(height))
    }

    pub fn area(self) -> Fixed {
        self.width * self.height
    }

    pub fn is_empty(self) -> bool {
        self.width.is_zero() || self.height.is_zero()
    }

    pub fn scale(self, factor: Fixed) -> Self {
        Self::new(self.width * factor, self.height * factor)
    }
}

impl Default for Size2D {
    fn default() -> Self {
        Self::ZERO
    }
}
