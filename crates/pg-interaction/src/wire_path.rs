use pg_model::{
    Document, Fixed, NodeFlags, NodeId, Point2D as P, PortSide as Side, Rect, Vector2D,
};

pub(crate) fn distance(a: P, b: P) -> f64 {
    let d = a.vector_to(b);
    d.x.to_f64().hypot(d.y.to_f64())
}

pub(crate) fn segment_distance(p: P, a: P, b: P) -> f64 {
    let v = a.vector_to(b);
    let w = a.vector_to(p);
    let (x, y) = (v.x.to_f64(), v.y.to_f64());
    let len = x * x + y * y;
    if len == 0. {
        return distance(p, a);
    }
    let t = ((x * w.x.to_f64() + y * w.y.to_f64()) / len).clamp(0., 1.);
    (w.x.to_f64() - t * x).hypot(w.y.to_f64() - t * y)
}

pub(crate) fn crosses(a: P, b: P, c: P, d: P) -> bool {
    fn side(a: P, b: P, p: P) -> i128 {
        let u = a.vector_to(b);
        let v = a.vector_to(p);
        (i128::from(u.x.raw()) * i128::from(v.y.raw())
            - i128::from(u.y.raw()) * i128::from(v.x.raw()))
        .signum()
    }
    Rect::from_min_max(a.min(b), a.max(b)).intersects(Rect::from_min_max(c.min(d), c.max(d)))
        && side(a, b, c) * side(a, b, d) <= 0
        && side(c, d, a) * side(c, d, b) <= 0
}

fn normal(side: Side, length: f64) -> Vector2D {
    match side {
        Side::Left => Vector2D::from_f64(-length, 0.),
        Side::Right => Vector2D::from_f64(length, 0.),
        Side::Top => Vector2D::from_f64(0., -length),
        Side::Bottom => Vector2D::from_f64(0., length),
    }
}

pub(crate) fn curve(a: P, b: P, sides: [Side; 2]) -> Vec<P> {
    let bend = (distance(a, b) * 0.5).clamp(18., 240.);
    let c = a + normal(sides[0], bend);
    let d = b + normal(sides[1], bend);
    let horizontal = matches!(sides[0], Side::Right | Side::Left);
    let aligned = if horizontal {
        (a.y - b.y).abs()
    } else {
        (a.x - b.x).abs()
    };
    let backwards = a.vector_to(b).dot(normal(sides[0], 1.)) <= Fixed::ZERO;
    // A collinear return wire needs a detour to avoid retracing itself.
    let detour = if aligned < Fixed::from_f64(36.)
        && (sides[0] == sides[1] || sides[1] == sides[0].opposite() && backwards)
    {
        -64.
    } else {
        0.
    };
    (0..=48)
        .map(|i| {
            let t = i as f64 / 48.;
            let s = 1. - t;
            let axis = |p: Fixed, q: Fixed, r: Fixed, u: Fixed| {
                s * s * s * p.to_f64()
                    + 3. * s * s * t * q.to_f64()
                    + 3. * s * t * t * r.to_f64()
                    + t * t * t * u.to_f64()
            };
            let lift = 16. * t * t * s * s * detour;
            P::from_f64(
                axis(a.x, c.x, d.x, b.x) + if horizontal { 0. } else { lift },
                axis(a.y, c.y, d.y, b.y) + if horizontal { lift } else { 0. },
            )
        })
        .collect()
}

pub(crate) fn route(
    doc: &Document,
    ends: [NodeId; 2],
    a: P,
    b: P,
    sides: [Side; 2],
    style: &str,
) -> Vec<P> {
    match style {
        "straight" => vec![a, b],
        "orthogonal" => orthogonal(doc, ends, a, b, sides),
        _ => curve(a, b, sides),
    }
}

fn orthogonal(doc: &Document, ends: [NodeId; 2], a: P, b: P, sides: [Side; 2]) -> Vec<P> {
    let pad = Fixed::from_f64(10.);
    let start = a + normal(sides[0], 10.);
    let end = b + normal(sides[1], 10.);
    let area = Rect::from_min_max(a.min(b), a.max(b)).inflate(Fixed::from_f64(96.));
    let obstacles: Vec<_> = doc
        .spatial()
        .query_rect(area)
        .into_iter()
        .filter(|id| {
            doc.nodes()
                .get(*id)
                .is_some_and(|n| !n.flags.contains(NodeFlags::HIDDEN))
        })
        .filter_map(|id| {
            Some((
                id,
                doc.spatial()
                    .bounds_of(id)?
                    .rect
                    .inflate(Fixed::from_f64(5.)),
            ))
        })
        .collect();
    let score = |path: &[P]| {
        path.windows(2)
            .enumerate()
            .map(|(i, s)| {
                let line = Rect::from_min_max(s[0].min(s[1]), s[0].max(s[1]));
                obstacles
                    .iter()
                    .filter(|(id, r)| {
                        !(i == 0 && ends[0] == *id || i + 2 == path.len() && ends[1] == *id)
                            && line.intersects(*r)
                    })
                    .count()
            })
            .sum::<usize>()
    };
    let mid = Rect::from_min_max(start.min(end), start.max(end)).center();
    let horizontal = |y| vec![a, start, P::new(start.x, y), P::new(end.x, y), end, b];
    let vertical = |x| vec![a, start, P::new(x, start.y), P::new(x, end.y), end, b];
    let direct = if matches!(sides[0], Side::Top | Side::Bottom) {
        horizontal(mid.y)
    } else {
        vertical(mid.x)
    };
    if score(&direct) == 0 {
        return direct;
    }
    let mut xs = vec![start.x, end.x, mid.x];
    let mut ys = vec![start.y, end.y, mid.y];
    for &(_, r) in &obstacles {
        xs.extend([r.min().x - pad, r.max().x + pad]);
        ys.extend([r.min().y - pad, r.max().y + pad]);
    }
    for lanes in [&mut xs, &mut ys] {
        lanes.sort_unstable();
        lanes.dedup();
    }
    let length = |path: &[P]| {
        path.windows(2)
            .map(|s| {
                let v = s[0].vector_to(s[1]);
                v.x.abs() + v.y.abs()
            })
            .fold(Fixed::ZERO, |a, b| a + b)
    };
    xs.into_iter()
        .map(vertical)
        .chain(ys.into_iter().map(horizontal))
        .min_by_key(|p| (score(p), length(p)))
        .unwrap_or(direct)
}
