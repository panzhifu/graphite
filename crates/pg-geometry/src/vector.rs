use serde::{Deserialize, Serialize};

use crate::Fixed;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Vector2D {
    pub x: Fixed,
    pub y: Fixed,
}

impl Vector2D {
    pub const ZERO: Self = Self::new(Fixed::ZERO, Fixed::ZERO);
    pub const ONE: Self = Self::new(Fixed::ONE, Fixed::ONE);

    pub const fn new(x: Fixed, y: Fixed) -> Self {
        Self { x, y }
    }

    pub fn from_f64(x: f64, y: f64) -> Self {
        Self::new(Fixed::from_f64(x), Fixed::from_f64(y))
    }

    pub fn length_squared(self) -> Fixed {
        self.x * self.x + self.y * self.y
    }

    pub fn dot(self, other: Self) -> Fixed {
        self.x * other.x + self.y * other.y
    }

    pub fn cross(self, other: Self) -> Fixed {
        self.x * other.y - self.y * other.x
    }

    pub fn scale(self, factor: Fixed) -> Self {
        Self::new(self.x * factor, self.y * factor)
    }
}

impl Default for Vector2D {
    fn default() -> Self {
        Self::ZERO
    }
}

impl std::ops::Add for Vector2D {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl std::ops::Sub for Vector2D {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl std::ops::Mul<Fixed> for Vector2D {
    type Output = Self;

    fn mul(self, rhs: Fixed) -> Self::Output {
        self.scale(rhs)
    }
}

impl std::ops::Neg for Vector2D {
    type Output = Self;

    fn neg(self) -> Self::Output {
        Self::new(-self.x, -self.y)
    }
}
