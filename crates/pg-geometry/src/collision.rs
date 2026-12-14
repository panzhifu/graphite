//! Axis-aligned collision primitives.
//!
//! Unlike [`Rect::intersects`] (a closed test where touching edges count),
//! collision needs a *strict* overlap: two shapes that merely touch must not
//! be pushed apart forever. The minimum-separation-axis result is the vector
//! that moves `b` out of `a` along the axis with the smaller overlap.

use crate::{Fixed, Rect, Vector2D};

/// Strict AABB overlap between `a` and `b`.
///
/// Returns the minimal translation vector that moves `b` so it no longer
/// overlaps `a`, or `None` when the rectangles do not overlap (including the
/// case where they only touch at an edge or corner).
pub fn separation(a: Rect, b: Rect) -> Option<Vector2D> {
    let overlap_x = a.max().x.min(b.max().x) - a.min().x.max(b.min().x);
    let overlap_y = a.max().y.min(b.max().y) - a.min().y.max(b.min().y);
    if overlap_x <= Fixed::ZERO || overlap_y <= Fixed::ZERO {
        return None;
    }

    let center_a = a.center();
    let center_b = b.center();
    if overlap_x <= overlap_y {
        // Push along x, away from a's centre.
        let dir = if center_b.x >= center_a.x {
            Fixed::ONE
        } else {
            -Fixed::ONE
        };
        Some(Vector2D::new(overlap_x * dir, Fixed::ZERO))
    } else {
        let dir = if center_b.y >= center_a.y {
            Fixed::ONE
        } else {
            -Fixed::ONE
        };
        Some(Vector2D::new(Fixed::ZERO, overlap_y * dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point2D;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(Point2D::from_f64(x, y), crate::Size2D::from_f64(w, h))
    }

    #[test]
    fn overlapping_rects_separate_along_smaller_axis() {
        let a = rect(0.0, 0.0, 100.0, 100.0);
        let b = rect(90.0, 20.0, 100.0, 100.0);
        // overlap_x = 10, overlap_y = 80 -> push right by 10
        let sep = separation(a, b).expect("should collide");
        assert_eq!(sep.x.to_f64(), 10.0);
        assert_eq!(sep.y.to_f64(), 0.0);
    }

    #[test]
    fn separation_pushes_away_from_centre() {
        let a = rect(0.0, 0.0, 100.0, 100.0);
        let b = rect(-90.0, 20.0, 100.0, 100.0);
        let sep = separation(a, b).expect("should collide");
        assert_eq!(sep.x.to_f64(), -10.0);
    }

    #[test]
    fn touching_edges_do_not_collide() {
        let a = rect(0.0, 0.0, 100.0, 100.0);
        let b = rect(100.0, 0.0, 50.0, 50.0);
        assert!(separation(a, b).is_none());
    }

    #[test]
    fn disjoint_rects_do_not_collide() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        let b = rect(50.0, 50.0, 10.0, 10.0);
        assert!(separation(a, b).is_none());
    }
}
