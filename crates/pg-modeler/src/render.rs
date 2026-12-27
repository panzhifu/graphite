use glam::{Mat3, Vec2, Vec3, Vec4};

use crate::{MAX_SIDE, Scene};

mod occlusion;
use occlusion::Occlusion;

const TILT: f32 = 10.0_f32.to_radians();
const EMPTY: u32 = u32::MAX;

#[derive(Debug, Clone)]
struct RawVertex {
    position: Vec3,
    normal: Vec3,
    albedo: Vec3,
    metallic: f32,
    roughness: f32,
}

pub(super) fn render(scene: &Scene, side: u32, yaw: f32) -> Result<Vec<u8>, String> {
    if !(1..=MAX_SIDE).contains(&side) {
        return Err(format!("图像边长应在 1 到 {MAX_SIDE} 像素之间"));
    }
    if !yaw.is_finite() {
        return Err("旋转角度无效".into());
    }
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for part in &scene.parts {
        let base = vertices.len() as u32;
        let albedo = Vec3::new(
            part.material.base_color[0],
            part.material.base_color[1],
            part.material.base_color[2],
        );
        for vertex in &part.mesh.vertices {
            vertices.push(RawVertex {
                position: vertex.position,
                normal: vertex.normal,
                albedo,
                metallic: part.material.metallic,
                roughness: part.material.roughness,
            });
        }
        triangles.extend(
            part.mesh
                .triangles
                .iter()
                .map(|tri| tri.map(|index| index + base)),
        );
    }
    if triangles.is_empty() {
        return Err("模型没有可渲染的三角形".into());
    }
    let side = side as usize;
    let projected = project(&vertices, side, yaw)?;
    let mut frame = Frame::new(side);
    let mut budget = 96 * side * side + 2_000_000;
    for (id, indices) in triangles.iter().enumerate() {
        let positions = indices.map(|i| projected[i as usize].position);
        frame.rasterize(id as u32, positions, &mut budget)?;
    }
    Ok(frame.resolve(&projected, &triangles))
}

struct ScreenVertex {
    position: Vec3,
    normal: Vec3,
    albedo: Vec3,
    metallic: f32,
    roughness: f32,
}

fn project(mesh: &[RawVertex], side: usize, yaw: f32) -> Result<Vec<ScreenVertex>, String> {
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    for v in mesh {
        if !v.position.is_finite()
            || !v.normal.is_finite()
            || !(0.0..=1.0).contains(&v.metallic)
            || !(0.0..=1.0).contains(&v.roughness)
        {
            return Err("模型顶点或材质数据无效".into());
        }
        low = low.min(v.position);
        high = high.max(v.position);
    }
    let pivot = low * 0.5 + high * 0.5;
    let (sin, cos) = TILT.sin_cos();
    let mut radius = 0.0_f32;
    let mut top = f32::NEG_INFINITY;
    let mut bottom = f32::INFINITY;
    for v in mesh {
        let p = v.position - pivot;
        let r = (p.x * p.x + p.z * p.z).sqrt();
        radius = radius.max(r);
        top = top.max(p.y * cos + r * sin);
        bottom = bottom.min(p.y * cos - r * sin);
    }
    let span = (2.0 * radius).max(top - bottom);
    if !span.is_normal() || span <= 0.0 {
        return Err("模型几何范围无效".into());
    }
    let scale = side as f32 * 0.92 / span;
    let center = side as f32 * 0.5;
    let rotation = Mat3::from_rotation_x(TILT) * Mat3::from_rotation_y(yaw);
    Ok(mesh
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
                albedo: v.albedo,
                metallic: v.metallic,
                roughness: v.roughness,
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
        *budget = budget.checked_sub(work).ok_or("模型三角形覆盖范围过大")?;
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
                let metallic = a.metallic * w + b.metallic * u + c.metallic * v;
                let roughness = a.roughness * w + b.roughness * u + c.roughness * v;
                color += shade(normal, albedo, metallic, roughness) * weight;
                covered += count;
            }
            if covered > 0 {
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

fn shade(n: Vec3, albedo: Vec3, metallic: f32, roughness: f32) -> Vec3 {
    let n = n.try_normalize().unwrap_or(Vec3::Z);
    let view = Vec3::Z;
    let metallic = metallic.clamp(0.0, 1.0);
    let roughness = roughness.clamp(0.04, 1.0);
    let f0 = Vec3::splat(0.04).lerp(albedo, metallic);
    let diffuse_color = albedo * (1.0 - metallic);

    let mut color = Vec3::ZERO;
    for (direction, radiance) in [
        (Vec3::new(-0.48, 0.70, 0.53), Vec3::new(2.25, 2.10, 1.92)),
        (Vec3::new(0.63, 0.24, 0.74), Vec3::new(0.32, 0.36, 0.42)),
    ] {
        let light = direction.try_normalize().unwrap_or(Vec3::Y);
        let n_dot_l = n.dot(light).max(0.0);
        if n_dot_l <= 0.0 {
            continue;
        }
        let half = (view + light).try_normalize().unwrap_or(n);
        let n_dot_v = n.dot(view).max(0.001);
        let n_dot_h = n.dot(half).max(0.0);
        let h_dot_v = half.dot(view).max(0.0);
        let alpha = roughness * roughness;
        let alpha2 = alpha * alpha;
        let denom = n_dot_h * n_dot_h * (alpha2 - 1.0) + 1.0;
        let distribution = alpha2 / (std::f32::consts::PI * denom * denom);
        let k = (roughness + 1.0).powi(2) / 8.0;
        let geometry =
            (n_dot_v / (n_dot_v * (1.0 - k) + k)) * (n_dot_l / (n_dot_l * (1.0 - k) + k));
        let fresnel = fresnel_schlick(f0, h_dot_v);
        let specular = fresnel * distribution * geometry / (4.0 * n_dot_v * n_dot_l).max(0.001);
        let kd = (Vec3::ONE - fresnel) * (1.0 - metallic);
        color += (kd * diffuse_color / std::f32::consts::PI + specular) * radiance * n_dot_l;
    }

    let sky = Vec3::new(0.24, 0.25, 0.29) + n.y * 0.06;
    color += diffuse_color * sky;
    let env_fresnel = fresnel_schlick_roughness(f0, n.dot(view).max(0.0), roughness);
    color += env_fresnel * Vec3::new(0.16, 0.19, 0.24) * (1.0 - roughness * 0.55);
    let rim = (1.0 - n.z.abs()).powi(3) * (0.05 + n.y * 0.025);
    color + Vec3::new(0.84, 0.93, 1.0) * rim
}

fn fresnel_schlick(f0: Vec3, cos_theta: f32) -> Vec3 {
    f0 + (Vec3::ONE - f0) * (1.0 - cos_theta).clamp(0.0, 1.0).powi(5)
}

fn fresnel_schlick_roughness(f0: Vec3, cos_theta: f32, roughness: f32) -> Vec3 {
    f0 + (Vec3::splat((1.0 - roughness).max(f0.x)) - f0) * (1.0 - cos_theta).clamp(0.0, 1.0).powi(5)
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
