use crate::{Point2D, Size2D, Vector2D};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub origin: Point2D,
    pub size: Size2D,
}

impl Rect {
    pub const fn new(origin: Point2D, size: Size2D) -> Self {
        Self { origin, size }
    }

    pub fn from_min_max(min: Point2D, max: Point2D) -> Self {
        let left = min.x.min(max.x);
        let top = min.y.min(max.y);
        let right = min.x.max(max.x);
        let bottom = min.y.max(max.y);

        Self::new(
            Point2D::new(left, top),
            Size2D::new(right - left, bottom - top),
        )
    }

    pub fn left(self) -> f32 {
        self.origin.x
    }

    pub fn top(self) -> f32 {
        self.origin.y
    }

    pub fn right(self) -> f32 {
        self.origin.x + self.size.width
    }

    pub fn bottom(self) -> f32 {
        self.origin.y + self.size.height
    }

    pub fn center(self) -> Point2D {
        Point2D::new(
            self.origin.x + self.size.width * 0.5,
            self.origin.y + self.size.height * 0.5,
        )
    }

    pub fn contains_point(self, point: Point2D) -> bool {
        point.x >= self.left()
            && point.x <= self.right()
            && point.y >= self.top()
            && point.y <= self.bottom()
    }

    pub fn intersects(self, other: Self) -> bool {
        self.left() <= other.right()
            && self.right() >= other.left()
            && self.top() <= other.bottom()
            && self.bottom() >= other.top()
    }

    pub fn translated(self, delta: Vector2D) -> Self {
        Self::new(self.origin.translate(delta), self.size)
    }

    pub fn expanded(self, amount: f32) -> Self {
        Self::from_min_max(
            Point2D::new(self.left() - amount, self.top() - amount),
            Point2D::new(self.right() + amount, self.bottom() + amount),
        )
    }

    pub fn bounding(points: impl IntoIterator<Item = Point2D>) -> Option<Self> {
        let mut points = points.into_iter();
        let first = points.next()?;

        Some(points.fold(Self::new(first, Size2D::ZERO), |acc, point| {
            Self::from_min_max(
                Point2D::new(
                    acc.left().min(point.x),
                    acc.top().min(point.y),
                ),
                Point2D::new(
                    acc.right().max(point.x),
                    acc.bottom().max(point.y),
                ),
            )
        }))
    }

    pub fn is_finite(self) -> bool {
        self.origin.is_finite() && self.size.is_finite()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_min_max_normalizes_reversed_corners() {
        let rect = Rect::from_min_max(Point2D::new(10.0, 20.0), Point2D::new(0.0, 5.0));

        assert_eq!(rect.left(), 0.0);
        assert_eq!(rect.top(), 5.0);
        assert_eq!(rect.right(), 10.0);
        assert_eq!(rect.bottom(), 20.0);
    }

    #[test]
    fn contains_and_intersects_use_closed_bounds() {
        let rect = Rect::new(Point2D::new(0.0, 0.0), Size2D::new(10.0, 10.0));

        assert!(rect.contains_point(Point2D::new(0.0, 0.0)));
        assert!(rect.contains_point(Point2D::new(10.0, 10.0)));
        assert!(!rect.contains_point(Point2D::new(10.1, 5.0)));

        let touching = Rect::new(Point2D::new(10.0, 5.0), Size2D::new(5.0, 5.0));
        assert!(rect.intersects(touching));
    }

    #[test]
    fn bounding_covers_all_points() {
        let rect = Rect::bounding([
            Point2D::new(4.0, 1.0),
            Point2D::new(-2.0, 8.0),
            Point2D::new(3.0, 3.0),
        ])
        .unwrap();

        assert_eq!(rect.left(), -2.0);
        assert_eq!(rect.top(), 1.0);
        assert_eq!(rect.right(), 4.0);
        assert_eq!(rect.bottom(), 8.0);
    }

    #[test]
    fn expanded_grows_on_all_sides() {
        let rect = Rect::new(Point2D::new(2.0, 3.0), Size2D::new(4.0, 5.0));

        assert_eq!(rect.expanded(1.5).left(), 0.5);
        assert_eq!(rect.expanded(1.5).top(), 1.5);
        assert_eq!(rect.expanded(1.5).right(), 7.5);
        assert_eq!(rect.expanded(1.5).bottom(), 9.5);
    }
}
