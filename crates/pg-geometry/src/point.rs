use serde::{Deserialize, Serialize};

use crate::{Fixed, Vector2D};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Point2D {
    pub x: Fixed,
    pub y: Fixed,
}

impl Point2D {
    pub const ORIGIN: Self = Self::new(Fixed::ZERO, Fixed::ZERO);

    pub const fn new(x: Fixed, y: Fixed) -> Self {
        Self { x, y }
    }

    pub fn from_f64(x: f64, y: f64) -> Self {
        Self::new(Fixed::from_f64(x), Fixed::from_f64(y))
    }

    pub fn translate(self, delta: Vector2D) -> Self {
        Self::new(self.x + delta.x, self.y + delta.y)
    }

    pub fn vector_to(self, other: Self) -> Vector2D {
        Vector2D::new(other.x - self.x, other.y - self.y)
    }

    pub fn distance_squared_to(self, other: Self) -> Fixed {
        let delta = self.vector_to(other);
        delta.length_squared()
    }

    pub fn min(self, other: Self) -> Self {
        Self::new(self.x.min(other.x), self.y.min(other.y))
    }

    pub fn max(self, other: Self) -> Self {
        Self::new(self.x.max(other.x), self.y.max(other.y))
    }
}

impl Default for Point2D {
    fn default() -> Self {
        Self::ORIGIN
    }
}

impl std::ops::Add<Vector2D> for Point2D {
    type Output = Self;

    fn add(self, rhs: Vector2D) -> Self::Output {
        self.translate(rhs)
    }
}

impl std::ops::Sub<Vector2D> for Point2D {
    type Output = Self;

    fn sub(self, rhs: Vector2D) -> Self::Output {
        self.translate(-rhs)
    }
}

impl std::ops::Sub for Point2D {
    type Output = Vector2D;

    fn sub(self, rhs: Self) -> Self::Output {
        self.vector_to(rhs)
    }
}
