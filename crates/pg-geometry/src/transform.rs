use serde::{Deserialize, Serialize};

use crate::{Fixed, Point2D, Rect, Size2D, Vector2D};

/// Local transform stored on a node. Coordinates are relative to the parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transform2D {
    pub position: Point2D,
    pub size: Size2D,
    /// Rotation in radians, quantized to fixed point.
    pub rotation: Fixed,
    pub scale: Vector2D,
    /// Normalized anchor inside `size` (0..1), the pivot of transformations.
    pub anchor: Point2D,
}

impl Transform2D {
    pub fn identity() -> Self {
        Self {
            position: Point2D::ORIGIN,
            size: Size2D::ZERO,
            rotation: Fixed::ZERO,
            scale: Vector2D::ONE,
            anchor: Point2D::from_f64(0.5, 0.5),
        }
    }

    pub fn at(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            position: Point2D::from_f64(x, y),
            size: Size2D::from_f64(width, height),
            ..Self::identity()
        }
    }

    /// Axis-aligned bounds before rotation. Rotation is applied in the
    /// world-bounds cache of the model layer, never here.
    pub fn local_bounds(&self) -> Rect {
        let scaled = self.size.scale(self.scale.x.abs());
        Rect::new(
            self.position.translate(-Vector2D::new(
                scaled.width * self.anchor.x,
                scaled.height * self.anchor.y,
            )),
            scaled,
        )
    }
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::identity()
    }
}
