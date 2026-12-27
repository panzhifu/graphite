use glam::Vec3;

use super::{EMPTY, Frame, ScreenVertex};

// Occlusion changes more slowly than coverage. Sample the depth buffer on
// a coarse grid and diffuse the estimate before applying it to the full image.
pub(super) struct Occlusion {
    stride: usize,
    step: usize,
    values: Vec<f32>,
}

impl Occlusion {
    pub(super) fn new(frame: &Frame, vertices: &[ScreenVertex], triangles: &[[u32; 3]]) -> Self {
        let step = frame.side.div_ceil(192);
        let stride = frame.side.div_ceil(step) + 1;
        let mut raw = vec![0.0; stride * stride];
        for y in (0..frame.side).step_by(step) {
            for x in (0..frame.side).step_by(step) {
                let hit = frame.pixels[y * frame.side + x][0];
                if hit.face == EMPTY {
                    continue;
                }
                let [a, b, c] = triangles[hit.face as usize].map(|i| vertices[i as usize].normal);
                let n = (a + (b - a) * hit.uv.x + (c - a) * hit.uv.y).normalize_or_zero();
                raw[y / step * stride + x / step] = estimate(frame, x, y, hit.depth, n);
            }
        }
        let mut values = vec![0.0; raw.len()];
        for y in 1..stride - 1 {
            for x in 1..stride - 1 {
                let i = y * stride + x;
                let row = |k: usize| raw[k - 1] + 2.0 * raw[k] + raw[k + 1];
                values[i] = (row(i - stride) + 2.0 * row(i) + row(i + stride)) / 16.0;
            }
        }
        Self {
            stride,
            step,
            values,
        }
    }

    pub(super) fn visibility(&self, x: usize, y: usize) -> f32 {
        let i = y / self.step * self.stride + x / self.step;
        let u = (x % self.step) as f32 / self.step as f32;
        let v = (y % self.step) as f32 / self.step as f32;
        let row = |k: usize| self.values[k] * (1.0 - u) + self.values[k + 1] * u;
        1.0 - (row(i) * (1.0 - v) + row(i + self.stride) * v)
    }
}

fn estimate(frame: &Frame, x: usize, y: usize, depth: f32, normal: Vec3) -> f32 {
    let unit = (frame.side as i32 / 128).max(1);
    let mut shadow = 0.;
    for (sx, sy) in [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (3, 1),
        (-3, -1),
        (-1, 3),
        (1, -3),
        (3, -2),
        (-3, 2),
        (2, 3),
        (-2, -3),
    ] {
        let (dx, dy) = (sx * unit, sy * unit);
        let px = (x as i32 + dx) as usize;
        let py = (y as i32 + dy) as usize;
        if px >= frame.side || py >= frame.side {
            continue;
        }
        let dz = frame.pixels[py * frame.side + px][0].depth - depth;
        if !dz.is_finite() {
            continue;
        }
        let delta = Vec3::new(dx as f32, -dy as f32, dz);
        let distance = delta.length();
        let horizon = normal.dot(delta) / distance;
        let falloff = (1.0 - distance / (unit as f32 * 16.)).max(0.);
        shadow += (horizon - 0.06).max(0.) * falloff;
    }
    (shadow * 0.09).min(0.48)
}
