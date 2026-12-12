use serde::{Deserialize, Serialize};

use crate::{Fixed, Point2D, Size2D, Vector2D};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub origin: Point2D,
    pub size: Size2D,
}

impl Rect {
    pub const ZERO: Self = Self::new(Point2D::ORIGIN, Size2D::ZERO);

    pub const fn new(origin: Point2D, size: Size2D) -> Self {
        Self { origin, size }
    }

    pub fn from_min_max(min: Point2D, max: Point2D) -> Self {
        Self::new(min, Size2D::new(max.x - min.x, max.y - min.y))
    }

    pub fn min(self) -> Point2D {
        self.origin
    }

    pub fn max(self) -> Point2D {
        Point2D::new(
            self.origin.x + self.size.width,
            self.origin.y + self.size.height,
        )
    }

    pub fn center(self) -> Point2D {
        Point2D::new(
            self.origin.x + self.size.width / Fixed::from_f64(2.0),
            self.origin.y + self.size.height / Fixed::from_f64(2.0),
        )
    }

    pub fn contains(self, point: Point2D) -> bool {
        let max = self.max();
        point.x >= self.origin.x && point.y >= self.origin.y && point.x <= max.x && point.y <= max.y
    }

    pub fn intersects(self, other: Self) -> bool {
        let self_max = self.max();
        let other_max = other.max();
        self.origin.x <= other_max.x
            && other.origin.x <= self_max.x
            && self.origin.y <= other_max.y
            && other.origin.y <= self_max.y
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        if !self.intersects(other) {
            return None;
        }
        let min = self.origin.max(other.origin);
        let max = self.max().min(other.max());
        Some(Self::from_min_max(min, max))
    }

    pub fn union(self, other: Self) -> Self {
        let min = self.origin.min(other.origin);
        let max = self.max().max(other.max());
        Self::from_min_max(min, max)
    }

    pub fn inflate(self, amount: Fixed) -> Self {
        Self::new(
            self.origin.translate(-Vector2D::new(amount, amount)),
            Size2D::new(
                self.size.width + amount * Fixed::from_f64(2.0),
                self.size.height + amount * Fixed::from_f64(2.0),
            ),
        )
    }

    pub fn translate(self, delta: Vector2D) -> Self {
        Self::new(self.origin.translate(delta), self.size)
    }
}

impl Default for Rect {
    fn default() -> Self {
        Self::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersection_and_union_are_closed() {
        let a = Rect::from_min_max(Point2D::from_f64(0.0, 0.0), Point2D::from_f64(10.0, 10.0));
        let b = Rect::from_min_max(Point2D::from_f64(5.0, 5.0), Point2D::from_f64(15.0, 15.0));
        assert_eq!(
            a.intersection(b).unwrap(),
            Rect::from_min_max(Point2D::from_f64(5.0, 5.0), Point2D::from_f64(10.0, 10.0))
        );
        assert_eq!(
            a.union(b),
            Rect::from_min_max(Point2D::from_f64(0.0, 0.0), Point2D::from_f64(15.0, 15.0))
        );
    }
}
