use crate::{Fixed, Point2D, Rect, Vector2D};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrangement {
    Row,
    Column,
    Grid,
}

impl Arrangement {
    /// Return translations in input order, keeping the selection's top-left corner.
    /// Rows read left to right, columns and grids top to bottom then left to right.
    /// Equal origins retain the caller's order.
    pub fn offsets(self, rects: &[Rect], gap: Fixed) -> Vec<Vector2D> {
        let Some(start) = rects.iter().map(|r| r.origin).reduce(Point2D::min) else {
            return Vec::new();
        };
        let mut order: Vec<_> = (0..rects.len()).collect();
        order.sort_by_key(|&index| {
            let Point2D { x, y } = rects[index].origin;
            match self {
                Self::Row => (x, y),
                Self::Column | Self::Grid => (y, x),
            }
        });

        let columns = match self {
            Self::Row => rects.len(),
            Self::Column => 1,
            Self::Grid => (rects.len() - 1).isqrt() + 1,
        };
        let mut widths = vec![Fixed::ZERO; columns];
        for (slot, &index) in order.iter().enumerate() {
            let column = slot % columns;
            widths[column] = widths[column].max(rects[index].size.width);
        }

        let mut offsets = vec![Vector2D::ZERO; rects.len()];
        let mut y = start.y;
        for row in order.chunks(columns) {
            let mut x = start.x;
            let mut height = Fixed::ZERO;
            for (&index, &width) in row.iter().zip(&widths) {
                let rect = rects[index];
                offsets[index] = rect.origin.vector_to(Point2D::new(x, y));
                x = x + width + gap;
                height = height.max(rect.size.height);
            }
            y = y + height + gap;
        }
        offsets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Size2D;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(Point2D::from_f64(x, y), Size2D::from_f64(w, h))
    }

    fn check(mode: Arrangement, input: &[Rect], expected: &[(f64, f64)]) {
        let gap = Fixed::from_f64(5.);
        let offsets = mode.offsets(input, gap);
        assert_eq!(input.len(), offsets.len());
        let placed: Vec<_> = input
            .iter()
            .zip(offsets)
            .map(|(rect, delta)| rect.translate(delta))
            .collect();
        assert_eq!(
            placed.iter().map(|r| r.origin).collect::<Vec<_>>(),
            expected
                .iter()
                .map(|&(x, y)| Point2D::from_f64(x, y))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            mode.offsets(&placed, gap),
            vec![Vector2D::ZERO; input.len()]
        );
    }

    #[test]
    fn rows_and_columns_keep_input_order_for_coincident_origins() {
        let rects = [
            rect(50., -10., 12., 30.),
            rect(-20., 50., 10., 14.),
            rect(-20., 40., 21., 22.),
            rect(-20., 40., 20., 25.),
        ];
        check(
            Arrangement::Row,
            &rects,
            &[(46., -10.), (31., -10.), (-20., -10.), (6., -10.)],
        );
        check(
            Arrangement::Column,
            &rects,
            &[(-20., -10.), (-20., 82.), (-20., 25.), (-20., 52.)],
        );
    }

    #[test]
    fn grid_uses_the_widest_in_each_column_and_tallest_in_each_row() {
        let rects = [
            rect(40., 0., 20., 50.),
            rect(10., 0., 10., 20.),
            rect(80., 0., 30., 10.),
            rect(80., 10., 90., 30.),
            rect(0., 10., 40., 30.),
        ];
        check(
            Arrangement::Grid,
            &rects[..4],
            &[(45., 0.), (10., 0.), (10., 55.), (45., 55.)],
        );
        check(
            Arrangement::Grid,
            &rects,
            &[(45., 0.), (0., 0.), (140., 0.), (45., 55.), (0., 55.)],
        );
    }

    #[test]
    fn empty_and_single_item_inputs_do_not_move() {
        for mode in [Arrangement::Row, Arrangement::Column, Arrangement::Grid] {
            check(mode, &[], &[]);
            check(mode, &[rect(10., -10., 20., 30.)], &[(10., -10.)]);
        }
    }
}
