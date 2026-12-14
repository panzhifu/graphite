//! Smart snapping and alignment guides.
//!
//! Pure logic: the host feeds world-space rectangles and a proposed delta;
//! this module returns the adjusted delta and the guide segments to draw.
//! All comparisons use `Fixed` so results are deterministic.

use pg_geometry::{Fixed, Point2D, Rect, Vector2D};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapSettings {
    pub enabled: bool,
    /// Screen pixels; converted to world units by the host before calling.
    pub threshold: Fixed,
    pub show_guides: bool,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: Fixed::from_f64(6.0),
            show_guides: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GuideAxis {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapGuide {
    pub axis: GuideAxis,
    /// World coordinate of the guide line.
    pub position: Fixed,
    /// Start of the guide segment on the other axis.
    pub from: Fixed,
    pub to: Fixed,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SnapResult {
    pub delta: Vector2D,
    pub guides: Vec<SnapGuide>,
}

fn anchors_x(rect: Rect) -> [Fixed; 3] {
    let max = rect.max();
    let center = rect.center();
    [rect.origin.x, center.x, max.x]
}

fn anchors_y(rect: Rect) -> [Fixed; 3] {
    let max = rect.max();
    let center = rect.center();
    [rect.origin.y, center.y, max.y]
}

/// Snap a proposed movement of `moving` rectangles against `candidates`.
///
/// `moving` and `candidates` are visual world rectangles (translation only).
/// The returned delta is relative to `proposed`; callers add it to their own
/// drag translation. Only the closest match on each axis wins.
pub fn snap_move(
    moving: &[Rect],
    candidates: &[Rect],
    proposed: Vector2D,
    settings: SnapSettings,
) -> SnapResult {
    if !settings.enabled || moving.is_empty() || candidates.is_empty() {
        return SnapResult {
            delta: proposed,
            guides: Vec::new(),
        };
    }
    let moved: Vec<Rect> = moving.iter().map(|rect| rect.translate(proposed)).collect();
    let moving_bounds = union_all(&moved);
    let candidate_bounds = union_all(candidates);
    let mut delta = proposed;
    let mut guides = Vec::new();

    // Vertical guides constrain horizontal movement.
    let mut best_x: Option<(Fixed, SnapGuide)> = None;
    for rect in &moved {
        for moving_value in anchors_x(*rect) {
            for candidate in candidates {
                for target_value in anchors_x(*candidate) {
                    let adjustment = target_value - moving_value;
                    if adjustment.abs() > settings.threshold {
                        continue;
                    }
                    let better = best_x
                        .as_ref()
                        .is_none_or(|(best, _)| adjustment.abs() < best.abs());
                    if better {
                        let position = target_value;
                        let from = moving_bounds.origin.y.min(candidate_bounds.origin.y)
                            - Fixed::from_f64(16.0);
                        let to = moving_bounds.max().y.max(candidate_bounds.max().y)
                            + Fixed::from_f64(16.0);
                        best_x = Some((
                            adjustment,
                            SnapGuide {
                                axis: GuideAxis::Vertical,
                                position,
                                from,
                                to,
                            },
                        ));
                    }
                }
            }
        }
    }
    if let Some((adjustment, guide)) = best_x {
        delta.x = delta.x + adjustment;
        if settings.show_guides {
            guides.push(guide);
        }
    }

    // Horizontal guides constrain vertical movement. Apply after shifting x so
    // the y comparisons use the final x positions.
    let shifted: Vec<Rect> = moving.iter().map(|rect| rect.translate(delta)).collect();
    let shifted_bounds = union_all(&shifted);
    let mut best_y: Option<(Fixed, SnapGuide)> = None;
    for rect in &shifted {
        for moving_value in anchors_y(*rect) {
            for candidate in candidates {
                for target_value in anchors_y(*candidate) {
                    let adjustment = target_value - moving_value;
                    if adjustment.abs() > settings.threshold {
                        continue;
                    }
                    let better = best_y
                        .as_ref()
                        .is_none_or(|(best, _)| adjustment.abs() < best.abs());
                    if better {
                        let from = shifted_bounds.origin.x.min(candidate_bounds.origin.x)
                            - Fixed::from_f64(16.0);
                        let to = shifted_bounds.max().x.max(candidate_bounds.max().x)
                            + Fixed::from_f64(16.0);
                        best_y = Some((
                            adjustment,
                            SnapGuide {
                                axis: GuideAxis::Horizontal,
                                position: target_value,
                                from,
                                to,
                            },
                        ));
                    }
                }
            }
        }
    }
    if let Some((adjustment, guide)) = best_y {
        delta.y = delta.y + adjustment;
        if settings.show_guides {
            guides.push(guide);
        }
    }
    SnapResult { delta, guides }
}

/// Convert a screen-space threshold in pixels into world units.
pub fn threshold_world(threshold_px: f32, scale: f32) -> Fixed {
    if scale <= 0.0 {
        return Fixed::from_f64(6.0);
    }
    Fixed::from_f64(threshold_px as f64 / scale as f64)
}

fn union_all(rects: &[Rect]) -> Rect {
    let mut result = rects[0];
    for &rect in &rects[1..] {
        result = result.union(rect);
    }
    result
}

/// Rect for a node's own visual footprint: center plus half its size.
pub fn visual_rect(position: Point2D, size: pg_geometry::Size2D) -> Rect {
    Rect::new(
        Point2D::new(
            position.x - size.width / Fixed::from_f64(2.0),
            position.y - size.height / Fixed::from_f64(2.0),
        ),
        size,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_geometry::Size2D;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(
            Point2D::from_f64(x + w / 2.0, y + h / 2.0),
            Size2D::from_f64(w, h),
        )
    }

    #[test]
    fn snaps_to_matching_left_edge() {
        let moving = [rect(103.0, 0.0, 100.0, 50.0)];
        let candidates = [rect(100.0, 0.0, 100.0, 50.0)];
        let result = snap_move(
            &moving,
            &candidates,
            Vector2D::new(Fixed::ZERO, Fixed::ZERO),
            SnapSettings::default(),
        );
        assert_eq!(result.delta.x, Fixed::from_f64(-3.0));
        assert!(
            result
                .guides
                .iter()
                .any(|guide| guide.axis == GuideAxis::Vertical)
        );
    }

    #[test]
    fn snaps_to_center_alignment() {
        let moving = [rect(0.0, 52.0, 100.0, 50.0)];
        let candidates = [rect(0.0, 0.0, 100.0, 50.0)];
        let result = snap_move(
            &moving,
            &candidates,
            Vector2D::new(Fixed::ZERO, Fixed::ZERO),
            SnapSettings::default(),
        );
        assert_eq!(result.delta.y, Fixed::from_f64(-2.0));
    }

    #[test]
    fn ignores_out_of_threshold_and_disabled() {
        let moving = [rect(200.0, 0.0, 100.0, 50.0)];
        let candidates = [rect(100.0, 0.0, 100.0, 50.0)];
        let result = snap_move(
            &moving,
            &candidates,
            Vector2D::new(Fixed::ZERO, Fixed::ZERO),
            SnapSettings::default(),
        );
        assert_eq!(result.delta, Vector2D::new(Fixed::ZERO, Fixed::ZERO));

        let result = snap_move(
            &[rect(103.0, 0.0, 100.0, 50.0)],
            &candidates,
            Vector2D::new(Fixed::ZERO, Fixed::ZERO),
            SnapSettings {
                enabled: false,
                ..SnapSettings::default()
            },
        );
        assert_eq!(result.delta.x, Fixed::ZERO);
        assert!(result.guides.is_empty());
    }
}
