//! Pointer resizing uses the visible layout captured at press time.
use pg_model::{
    Document, NodeId, Point2D, Rect, ResolvedCommand, Size2D, SizeAdjust, Transform2D, Vector2D,
    collision::CollisionDrag,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
    NW,
}
impl Handle {
    pub const ALL: [Self; 8] = [
        Self::N,
        Self::NE,
        Self::E,
        Self::SE,
        Self::S,
        Self::SW,
        Self::W,
        Self::NW,
    ];
    fn axes(self) -> (f64, f64) {
        use Handle::*;
        match self {
            N => (0., -1.),
            NE => (1., -1.),
            E => (1., 0.),
            SE => (1., 1.),
            S => (0., 1.),
            SW => (-1., 1.),
            W => (-1., 0.),
            NW => (-1., -1.),
        }
    }
    pub fn position(self, rect: Rect, gap: f64) -> Point2D {
        let (x, y) = self.axes();
        rect.center()
            + Vector2D::from_f64(
                x * (rect.size.width.to_f64() * 0.5 + gap),
                y * (rect.size.height.to_f64() * 0.5 + gap),
            )
    }
    pub fn resized(
        self,
        start: Transform2D,
        delta: Vector2D,
        min: Size2D,
        shift: bool,
        alt: bool,
    ) -> Transform2D {
        if delta == Vector2D::ZERO {
            return start;
        }
        let (x, y) = self.axes();
        let factor = if alt { 2. } else { 1. };
        let (w, h) = (start.size.width.to_f64(), start.size.height.to_f64());
        let (dw, dh) = (x * delta.x.to_f64() * factor, y * delta.y.to_f64() * factor);
        let (mw, mh) = (min.width.to_f64(), min.height.to_f64());
        let (width, height) = if shift {
            // Project corner motion onto the original diagonal. Side handles
            // constrain only one axis and grow symmetrically on the other.
            let change = (dw * w + dh * h) / (x * x * w * w + y * y * h * h);
            let ratio = (1. + change).max(mw / w).max(mh / h);
            (w * ratio, h * ratio)
        } else {
            ((w + dw).max(mw), (h + dh).max(mh))
        };
        let size = Size2D::from_f64(width, height);
        let anchor = |axis: f64| if alt { 0.5 } else { (1. - axis) * 0.5 };
        let offset = Vector2D::from_f64(
            (w - size.width.to_f64()) * anchor(x),
            (h - size.height.to_f64()) * anchor(y),
        );
        Transform2D {
            position: start.position + offset,
            size,
            ..start
        }
    }
}

pub struct ResizeDrag {
    pub id: NodeId,
    pub handle: Handle,
    origin: Point2D,
    start: Transform2D,
    minimum: Size2D,
    scene: CollisionDrag,
}
impl ResizeDrag {
    pub fn begin(
        layout: &Document,
        id: NodeId,
        handle: Handle,
        origin: Point2D,
        minimum: Size2D,
        options: pg_model::collision::CollisionOptions,
    ) -> Option<Self> {
        let node = layout.nodes().get(id)?;
        if node.transform.size.is_empty()
            || node.flags.contains(pg_model::NodeFlags::LOCKED)
            || node.flags.contains(pg_model::NodeFlags::HIDDEN)
        {
            return None;
        }
        Some(Self {
            id,
            handle,
            origin,
            start: node.transform,
            minimum,
            scene: CollisionDrag::new(layout, [id].into(), options),
        })
    }
    pub fn update(
        &mut self,
        point: Point2D,
        shift: bool,
        alt: bool,
    ) -> BTreeMap<NodeId, Transform2D> {
        let t = self.handle.resized(
            self.start,
            self.origin.vector_to(point),
            self.minimum,
            shift,
            alt,
        );
        self.scene.resize(self.id, t).clone()
    }
}

pub fn commands(
    doc: &Document,
    id: NodeId,
    mode: SizeAdjust,
    changes: &BTreeMap<NodeId, Transform2D>,
) -> Vec<ResolvedCommand> {
    let Some(&transform) = changes.get(&id) else {
        return vec![];
    };
    let mut result = vec![ResolvedCommand::ResizeNode {
        id,
        transform,
        mode,
    }];
    for (&other, t) in changes {
        if other == id {
            continue;
        }
        if let Some(node) = doc.nodes().get(other)
            && node.transform.position != t.position
        {
            result.push(ResolvedCommand::SetTransform {
                id: other,
                transform: Transform2D {
                    position: t.position,
                    ..node.transform
                },
            });
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_handles_keep_the_opposite_edge_or_corner_fixed() {
        let t = Transform2D::at(40., 60., 100., 80.);
        let min = Size2D::from_f64(32., 32.);
        for handle in Handle::ALL {
            let (x, y) = handle.axes();
            let result = handle.resized(t, Vector2D::from_f64(10. * x, 12. * y), min, false, false);
            assert_eq!(
                result.position,
                Point2D::from_f64(40. + 10. * x.min(0.), 60. + 12. * y.min(0.))
            );
            assert_eq!(
                result.size,
                Size2D::from_f64(100. + 10. * x.abs(), 80. + 12. * y.abs())
            );
            let tiny = handle.resized(
                t,
                Vector2D::from_f64(-999. * x, -999. * y),
                min,
                false,
                false,
            );
            assert_eq!(
                tiny.size,
                Size2D::from_f64(
                    if x == 0. { 100. } else { 32. },
                    if y == 0. { 80. } else { 32. }
                )
            );
        }
    }

    #[test]
    fn modifiers_keep_center_and_proportions_even_at_minimum() {
        let t = Transform2D::at(10., 20., 200., 100.);
        let min = Size2D::from_f64(40., 32.);
        for handle in Handle::ALL {
            let (x, y) = handle.axes();
            for shift in [false, true] {
                let result =
                    handle.resized(t, Vector2D::from_f64(x * 30., y * 20.), min, shift, true);
                assert_eq!(
                    Rect::new(result.position, result.size).center(),
                    Point2D::from_f64(110., 70.)
                );
                if shift {
                    assert_eq!(result.size.width.to_f64(), 2. * result.size.height.to_f64());
                }
            }
            let tiny = handle.resized(
                t,
                Vector2D::from_f64(x * -500., y * -500.),
                min,
                true,
                false,
            );
            assert_eq!(tiny.size, Size2D::from_f64(64., 32.));
        }
        let east = Handle::E.resized(t, Vector2D::from_f64(40., 0.), min, true, false);
        assert_eq!(east, Transform2D::at(10., 10., 240., 120.));
    }
}
