use std::f32::consts::{FRAC_PI_2, TAU};

use glam::{Quat, Vec3};

use super::{Surface, check_center, check_radii};

const STEPS: usize = 8;
const CAP_STEPS: usize = 6;

#[derive(Clone, Copy)]
struct Ring {
    center: Vec3,
    u: Vec3,
    v: Vec3,
}

impl Ring {
    fn position(self, sin: f32, cos: f32) -> Vec3 {
        self.center + self.u * cos + self.v * sin
    }

    fn cap(self, angle: f32) -> Self {
        let (sin, cos) = angle.sin_cos();
        let axis = self.u.cross(self.v).normalize();
        let depth = self.u.length().min(self.v.length());
        Self {
            center: self.center + axis * depth * sin,
            u: self.u * cos,
            v: self.v * cos,
        }
    }
}

// Monotone Hermite segments keep radii positive and wing stations ordered.
fn sample<const N: usize>(controls: &[[f32; N]]) -> Vec<[f32; N]> {
    let mut out = Vec::with_capacity((controls.len() - 1) * STEPS + 1);
    let slope = |a: f32, b: f32| {
        if a * b <= 0.0 {
            0.0
        } else {
            2.0 * a * b / (a + b)
        }
    };
    let last = controls.len() - 1;
    for i in 0..last {
        let a = controls[i.saturating_sub(1)];
        let b = controls[i];
        let c = controls[i + 1];
        let d = controls[(i + 2).min(last)];
        for step in 0..STEPS {
            let t = step as f32 / STEPS as f32;
            let s = 1.0 - t;
            out.push(std::array::from_fn(|j| {
                let delta = c[j] - b[j];
                let m = if i == 0 {
                    delta
                } else {
                    slope(b[j] - a[j], delta)
                };
                let n = if i + 1 == last {
                    delta
                } else {
                    slope(delta, d[j] - c[j])
                };
                b[j] + t * t * (1.0 + 2.0 * s) * delta + s * t * (s * m - t * n)
            }));
        }
    }
    out.push(controls[last]);
    out
}

impl Surface<'_> {
    pub(super) fn tube(&mut self, points: &[[f32; 4]]) -> Result<(), String> {
        if !(2..=64).contains(&points.len()) {
            return Err("管道应有 2 到 64 个路径点".into());
        }
        for &[x, y, z, r] in points {
            check_center([x, y, z])?;
            check_radii(&[r])?;
        }
        let center = |[x, y, z, _]: [f32; 4]| Vec3::new(x, y, z);
        if points
            .windows(2)
            .any(|p| center(p[0]).distance(center(p[1])) < 1e-5)
        {
            return Err("管道相邻路径点过近".into());
        }

        let path = sample(points);
        let mut axis = (center(path[1]) - center(path[0]))
            .try_normalize()
            .ok_or("管道起点与下一点过近")?;
        let mut u = axis.any_orthonormal_vector();
        let mut rings = Vec::with_capacity(path.len());
        for (i, &point) in path.iter().enumerate() {
            let prev = center(path[i.saturating_sub(1)]);
            let next = center(path[(i + 1).min(path.len() - 1)]);
            let tangent = (next - prev).try_normalize().ok_or("管道路径折返或过短")?;
            if axis.dot(tangent) < -0.99 {
                return Err("管道路径折返，请增加转弯过渡点".into());
            }
            // Parallel transport avoids flipping the cross-section at inflections.
            u = Quat::from_rotation_arc(axis, tangent) * u;
            let v = tangent.cross(u).normalize();
            u = v.cross(tangent);
            axis = tangent;
            rings.push(Ring {
                center: center(point),
                u: u * point[3],
                v: v * point[3],
            });
        }
        self.sweep(&rings, 24)
    }

    pub(super) fn wing(&mut self, sections: &[[f32; 5]]) -> Result<(), String> {
        if !(2..=64).contains(&sections.len()) {
            return Err("翼面应有 2 到 64 个截面".into());
        }
        for &[x, y, z, h, d] in sections {
            check_center([x, y, z])?;
            check_radii(&[h, d])?;
        }
        if sections.windows(2).any(|s| s[1][0] <= s[0][0]) {
            return Err("翼面截面的 x 坐标应严格递增".into());
        }
        let rings: Vec<_> = sample(sections)
            .into_iter()
            .map(|[x, y, z, h, d]| Ring {
                center: Vec3::new(x, y, z),
                u: Vec3::Y * h,
                v: Vec3::Z * d,
            })
            .collect();
        self.sweep(&rings, 40)
    }

    fn sweep(&mut self, body: &[Ring], sides: u32) -> Result<(), String> {
        let first = body[0];
        let last = body[body.len() - 1];
        let angle = FRAC_PI_2 / CAP_STEPS as f32;
        let mut rings = Vec::with_capacity(body.len() + 2 * CAP_STEPS);
        rings.extend((1..=CAP_STEPS).rev().map(|i| first.cap(-angle * i as f32)));
        rings.extend_from_slice(body);
        rings.extend((1..=CAP_STEPS).map(|i| last.cap(angle * i as f32)));
        let start = self.vertex(rings[0].center, -first.u.cross(first.v).normalize());
        for triad in rings.windows(3) {
            let [before, ring, after] = [triad[0], triad[1], triad[2]];
            for i in 0..sides {
                let (sin, cos) = (TAU * i as f32 / sides as f32).sin_cos();
                let pos = ring.position(sin, cos);
                let across = ring.v * cos - ring.u * sin;
                let along = after.position(sin, cos) - before.position(sin, cos);
                let mut normal = across.cross(along).try_normalize().ok_or("曲面截面退化")?;
                if normal.dot(pos - ring.center) < 0.0 {
                    normal = -normal;
                }
                self.vertex(pos, normal);
            }
        }
        let end = self.vertex(
            rings[rings.len() - 1].center,
            last.u.cross(last.v).normalize(),
        );
        self.close_rings(start, end, sides);
        Ok(())
    }
}
