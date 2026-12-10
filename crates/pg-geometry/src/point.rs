use std::ops::{Add, Sub};

use serde::{Deserialize, Serialize};

use crate::Vector2D;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point2D {
    pub x: f32,
    pub y: f32,
}

impl Point2D {
    pub const ORIGIN: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn distance_to(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }

    pub fn translate(self, delta: Vector2D) -> Self {
        Self::new(self.x + delta.x, self.y + delta.y)
    }

    pub fn vector_to(self, other: Self) -> Vector2D {
        Vector2D::new(other.x - self.x, other.y - self.y)
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

impl Add<Vector2D> for Point2D {
    type Output = Self;

    fn add(self, rhs: Vector2D) -> Self::Output {
        self.translate(rhs)
    }
}

impl Sub<Vector2D> for Point2D {
    type Output = Self;

    fn sub(self, rhs: Vector2D) -> Self::Output {
        self.translate(-rhs)
    }
}

impl Sub<Point2D> for Point2D {
    type Output = Vector2D;

    fn sub(self, rhs: Point2D) -> Self::Output {
        Vector2D::new(self.x - rhs.x, self.y - rhs.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_subtraction_yields_vector() {
        let a = Point2D::new(3.0, 4.0);
        let b = Point2D::new(1.0, 1.0);

        assert_eq!(b.vector_to(a), Vector2D::new(2.0, 3.0));
        assert_eq!(a - b, Vector2D::new(2.0, 3.0));
    }

    #[test]
    fn translated_point_is_finite() {
        let moved = Point2D::ORIGIN + Vector2D::new(-5.0, 7.5);

        assert_eq!(moved, Point2D::new(-5.0, 7.5));
        assert!(moved.is_finite());
    }
}
