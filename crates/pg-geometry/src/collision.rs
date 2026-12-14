//! Axis-aligned collision primitives.
//!
//! Unlike [`Rect::intersects`] (a closed test where touching edges count),
//! collision needs a *strict* overlap: two shapes that merely touch must not
//! be pushed apart forever. The minimum-separation-axis result is the vector
//! that moves `b` out of `a` along the axis with the smaller overlap.

use crate::{Fixed, Rect, Vector2D};

/// Minimum translation vector that moves `b` completely out of `a`.
///
/// Returns `None` when the rectangles do not strictly overlap (touching edges
/// are not a collision). The push is along the axis with the smaller required
/// displacement, using `a`'s edges as the target so that even a fully contained
/// `b` is separated in one step. Mirrors Project Graph's `collideWithOtherEntity`.
pub fn separation(a: Rect, b: Rect) -> Option<Vector2D> {
    let overlap_x = a.max().x.min(b.max().x) - a.min().x.max(b.min().x);
    let overlap_y = a.max().y.min(b.max().y) - a.min().y.max(b.min().y);
    if overlap_x <= Fixed::ZERO || overlap_y <= Fixed::ZERO {
        return None;
    }

    let center_a = a.center();
    let center_b = b.center();
    // Required displacement to push b past a's edge on each axis. Unlike the
    // raw overlap, this also separates contained rectangles in one step.
    let dx = if center_b.x >= center_a.x {
        a.max().x - b.min().x
    } else {
        a.min().x - b.max().x
    };
    let dy = if center_b.y >= center_a.y {
        a.max().y - b.min().y
    } else {
        a.min().y - b.max().y
    };
    // Strict `<` means ties pick the Y axis, matching Project Graph's entity
    // collision (its Section solver picks X on ties, a known inconsistency).
    if dx.abs() < dy.abs() {
        Some(Vector2D::new(dx, Fixed::ZERO))
    } else {
        Some(Vector2D::new(Fixed::ZERO, dy))
    }
}

/// Push along the first face contacted during a linear translation. Stop
/// carrying the neighbour when the perpendicular projections cease to overlap.
pub fn swept_push(start: Rect, delta: Vector2D, other: Rect) -> Option<Vector2D> {
    if start.size.is_empty() || other.size.is_empty() {
        return None;
    }
    if separation(start, other).is_some() {
        return separation(start.translate(delta), other);
    }
    // Distances are signed in the direction of travel. Entry and exit times
    // are fractions of the frame, compared by cross multiplication.
    let interval = |a: Fixed, b: Fixed, c: Fixed, d: Fixed, v: Fixed| {
        if v.is_zero() {
            return (a < d && c < b).then_some((-1_i128, 2_i128, 1_i128));
        }
        let (enter, exit) = if v.is_negative() {
            (a - d, b - c)
        } else {
            (c - b, d - a)
        };
        Some((
            i128::from(enter.raw()),
            i128::from(exit.raw()),
            i128::from(v.abs().raw()),
        ))
    };
    let x = interval(
        start.min().x,
        start.max().x,
        other.min().x,
        other.max().x,
        delta.x,
    )?;
    let y = interval(
        start.min().y,
        start.max().y,
        other.min().y,
        other.max().y,
        delta.y,
    )?;
    let horizontal = x.0 * y.2 > y.0 * x.2;
    let ((entry, _, speed), (_, exit, cross_speed), velocity) = if horizontal {
        (x, y, delta.x)
    } else {
        (y, x, delta.y)
    };
    if entry < 0 || entry >= speed || exit * speed <= entry * cross_speed {
        return None;
    }
    let travel = speed * exit.min(cross_speed) / cross_speed - entry;
    if travel <= 0 {
        return None;
    }
    let push = Fixed::from_raw(travel as i64 * velocity.raw().signum());
    Some(if horizontal {
        Vector2D::new(push, Fixed::ZERO)
    } else {
        Vector2D::new(Fixed::ZERO, push)
    })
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

    #[test]
    fn sweep_respects_direction_touching_and_diagonal_exit() {
        let a = rect(0., 0., 10., 10.);
        let push = |x, y, b| swept_push(a, Vector2D::from_f64(x, y), b);
        assert_eq!(
            push(-100., 0., rect(-50., 0., 10., 10.)),
            Some(Vector2D::from_f64(-60., 0.))
        );
        assert_eq!(push(100., 0., rect(50., 10., 10., 10.)), None);
        assert_eq!(push(100., 100., rect(50., 0., 10., 10.)), None);
        assert_eq!(
            push(100., 100., rect(50., 45., 10., 10.)),
            Some(Vector2D::from_f64(15., 0.))
        );
        assert_eq!(push(40., 0., rect(50., 0., 10., 10.)), None);
    }
}
