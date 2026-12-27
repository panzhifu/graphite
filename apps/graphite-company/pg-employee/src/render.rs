use glam::{Mat3, Vec2, Vec3, Vec4};

use crate::Mesh;

mod occlusion;
use occlusion::Occlusion;

const MAX_SIDE: u32 = 1_536;
const TILT: f32 = 10.0_f32.to_radians();
const EMPTY: u32 = u32::MAX;

pub(crate) fn render(mesh: &Mesh, side: u32, yaw: f32) -> Result<Vec<u8>, String> {
    if !(1..=MAX_SIDE).contains(&side) {
        return Err(format!("头像边长应在 1 到 {MAX_SIDE} 像素之间"));
    }
    if !yaw.is_finite() {
        return Err("头像旋转角度无效".into());
    }
    if mesh.triangles.is_empty() || mesh.triangles.len() >= EMPTY as usize {
        return Err("头像三角形数量无效".into());
    }
    let side = side as usize;
    let vertices = project(mesh, side, yaw)?;
    let mut frame = Frame::new(side);
    // Bound work even for a mesh made of many overlapping, screen-sized faces.
    let mut budget = 96 * side * side + 2_000_000;
    for (id, indices) in mesh.triangles.iter().enumerate() {
        if indices
            .iter()
            .any(|&index| index as usize >= vertices.len())
        {
            return Err("头像三角形索引越界".into());
        }
        let positions = indices.map(|i| vertices[i as usize].position);
        frame.rasterize(id as u32, positions, &mut budget)?;
    }
    Ok(frame.resolve(&vertices, &mesh.triangles))
}

struct ScreenVertex {
    position: Vec3,
    normal: Vec3,
    albedo: Vec3,
    gloss: f32,
}

fn project(mesh: &Mesh, side: usize, yaw: f32) -> Result<Vec<ScreenVertex>, String> {
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    for v in &mesh.vertices {
        if !v.position.is_finite() || !v.normal.is_finite() || !(0.0..=1.0).contains(&v.gloss) {
            return Err("头像顶点数据无效".into());
        }
        low = low.min(v.position);
        high = high.max(v.position);
    }
    let pivot = low * 0.5 + high * 0.5;
    let (sin, cos) = TILT.sin_cos();
    let mut radius = 0.0_f32;
    let mut top = f32::NEG_INFINITY;
    let mut bottom = f32::INFINITY;
    // Over a full turn each vertex sweeps a circle. Its projected vertical
    // extrema depend on that circle's radius, not the widest part of the mesh.
    for v in &mesh.vertices {
        let p = v.position - pivot;
        let r = (p.x * p.x + p.z * p.z).sqrt();
        radius = radius.max(r);
        top = top.max(p.y * cos + r * sin);
        bottom = bottom.min(p.y * cos - r * sin);
    }
    let span = (2.0 * radius).max(top - bottom);
    if !span.is_normal() || span <= 0.0 {
        return Err("头像几何范围无效".into());
    }
    let scale = side as f32 * 0.92 / span;
    let center = side as f32 * 0.5;
    let rotation = Mat3::from_rotation_x(TILT) * Mat3::from_rotation_y(yaw);
    let linear: [f32; 256] = std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    Ok(mesh
        .vertices
        .iter()
        .map(|v| {
            let p = rotation * (v.position - pivot);
            ScreenVertex {
                position: Vec3::new(
                    center + p.x * scale,
                    center - (p.y - (top + bottom) * 0.5) * scale,
                    p.z * scale,
                ),
                normal: rotation * v.normal,
                albedo: Vec3::from_array(v.color.map(|c| linear[c as usize])),
                gloss: v.gloss,
            }
        })
        .collect())
}

#[derive(Clone, Copy)]
struct Hit {
    depth: f32,
    face: u32,
    uv: Vec2,
}

struct Frame {
    side: usize,
    pixels: Vec<[Hit; 4]>,
}

impl Frame {
    fn new(side: usize) -> Self {
        let empty = Hit {
            depth: f32::NEG_INFINITY,
            face: EMPTY,
            uv: Vec2::ZERO,
        };
        Self {
            side,
            pixels: vec![[empty; 4]; side * side],
        }
    }

    fn rasterize(
        &mut self,
        face: u32,
        [a, b, c]: [Vec3; 3],
        budget: &mut usize,
    ) -> Result<(), String> {
        let ab = b - a;
        let ac = c - a;
        let area = ab.truncate().perp_dot(ac.truncate());
        if area.abs() < 1e-8 {
            return Ok(());
        }
        let low = a.min(b).min(c);
        let high = a.max(b).max(c);
        let x0 = low.x as usize;
        let y0 = low.y as usize;
        let x1 = (high.x.ceil() as usize).min(self.side);
        let y1 = (high.y.ceil() as usize).min(self.side);
        let work = x1.saturating_sub(x0) * y1.saturating_sub(y0);
        *budget = budget.checked_sub(work).ok_or("头像三角形覆盖范围过大")?;

        // Rotated four-sample grid. Test all samples in parallel, including
        // back faces so thin two-sided fins remain visible at every yaw.
        let offset_x = Vec4::new(0.375, 0.875, 0.125, 0.625);
        let offset_y = Vec4::new(0.125, 0.375, 0.625, 0.875);
        let inv = area.recip();
        for y in y0..y1 {
            let dy = offset_y + (y as f32 - a.y);
            for x in x0..x1 {
                let dx = offset_x + (x as f32 - a.x);
                let u = (dx * ac.y - dy * ac.x) * inv;
                let v = (dy * ab.x - dx * ab.y) * inv;
                let inside = u.min(v).min(Vec4::ONE - u - v).cmpge(Vec4::splat(-1e-6));
                if !inside.any() {
                    continue;
                }
                let depths = Vec4::splat(a.z) + u * ab.z + v * ac.z;
                let samples = &mut self.pixels[y * self.side + x];
                for (i, hit) in samples.iter_mut().enumerate() {
                    if inside.bitmask() & (1 << i) != 0 && depths[i] > hit.depth {
                        *hit = Hit {
                            depth: depths[i],
                            face,
                            uv: Vec2::new(u[i], v[i]),
                        };
                    }
                }
            }
        }
        Ok(())
    }
}

impl Frame {
    fn resolve(&self, vertices: &[ScreenVertex], triangles: &[[u32; 3]]) -> Vec<u8> {
        let occlusion = Occlusion::new(self, vertices, triangles);
        let mut rgba = vec![0; self.pixels.len() * 4];
        for (index, pixel) in self.pixels.iter().enumerate() {
            let mut remaining = *pixel;
            let mut color = Vec3::ZERO;
            let mut covered = 0;
            // Shade once at the centroid of each visible face's samples.
            for i in 0..4 {
                let mut hit = remaining[i];
                if hit.face == EMPTY {
                    continue;
                }
                let mut count = 1;
                for other in &mut remaining[i + 1..] {
                    if other.face == hit.face {
                        hit.uv += other.uv;
                        other.face = EMPTY;
                        count += 1;
                    }
                }
                let weight = count as f32;
                let [a, b, c] = triangles[hit.face as usize].map(|j| &vertices[j as usize]);
                let Vec2 { x: u, y: v } = hit.uv / weight;
                let w = 1.0 - u - v;
                let normal = (a.normal * w + b.normal * u + c.normal * v).normalize_or_zero();
                let albedo = a.albedo * w + b.albedo * u + c.albedo * v;
                let gloss = a.gloss * w + b.gloss * u + c.gloss * v;
                color += lighting(normal, albedo, gloss) * weight;
                covered += count;
            }
            if covered > 0 {
                // Transparent samples only affect coverage. RGB is straight alpha.
                let visibility = occlusion.visibility(index % self.side, index / self.side);
                let rgb = (color * (visibility / covered as f32)).to_array().map(srgb);
                let start = index * 4;
                rgba[start..start + 3].copy_from_slice(&rgb);
                rgba[start + 3] = ((covered * 255 + 2) / 4) as u8;
            }
        }
        rgba
    }
}

fn lighting(n: Vec3, albedo: Vec3, gloss: f32) -> Vec3 {
    let key = n.dot(Vec3::new(-0.48, 0.70, 0.53));
    let fill = n.dot(Vec3::new(0.63, 0.24, 0.74)).max(0.0);
    let sky = Vec3::new(0.335, 0.347, 0.39) + n.y * 0.085;
    let diffuse = sky
        + Vec3::new(0.81, 0.765, 0.70) * ((key + 0.24) / 1.24).max(0.0)
        + Vec3::new(0.135, 0.155, 0.185) * fill;
    let half = n.dot(Vec3::new(-0.274, 0.400, 0.875)).clamp(0.0, 1.0);
    let broad = half.powi(16);
    let specular = broad * (0.043 + 0.075 * gloss) + broad.powi(10) * gloss * gloss * 1.6;
    let rim = (1.0 - n.z.abs()).powi(3) * (0.082 + n.y * 0.047);
    albedo * diffuse + Vec3::new(0.84, 0.93, 1.0) * rim + specular
}

fn srgb(linear: f32) -> u8 {
    let mapped = if linear > 0.84 {
        1.0 - 0.16 / (1.0 + (linear - 0.84) / 0.16)
    } else {
        linear
    };
    let encoded = if mapped <= 0.0031308 {
        12.92 * mapped
    } else {
        1.055 * mapped.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests;
