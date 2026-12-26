use std::f32::consts::{FRAC_PI_2, TAU};

use glam::{Quat, Vec3};
use serde::Deserialize;

use crate::{Mesh, Model, Vertex, glb::Metadata};

mod sweep;
#[cfg(test)]
mod tests;

pub(super) const MAX_VERTICES: usize = 200_000;
pub(super) const MAX_TRIANGLES: usize = 400_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    schema_version: u32,
    employee_id: String,
    title: String,
    intent: String,
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Part {
    color: String,
    #[serde(default = "default_gloss")]
    gloss: f32,
    #[serde(default)]
    center: [f32; 3],
    #[serde(default)]
    rotation: [f32; 3],
    #[serde(flatten)]
    shape: Shape,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Shape {
    Ellipsoid {
        radii: [f32; 3],
    },
    Box {
        radii: [f32; 3],
        #[serde(default = "default_exponent")]
        exponent: f32,
    },
    Tube {
        points: Vec<[f32; 4]>,
    },
    Wing {
        sections: Vec<[f32; 5]>,
    },
    Prism {
        radii: [f32; 3],
        #[serde(default = "default_sides")]
        sides: usize,
    },
}

fn default_gloss() -> f32 {
    0.35
}

fn default_exponent() -> f32 {
    0.5
}

fn default_sides() -> usize {
    6
}

pub(super) fn build(bytes: &[u8]) -> Result<Model, String> {
    let recipe: Recipe =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
            .map_err(|error| format!("形象配方 JSON 无效，{error}"))?;
    let metadata = Metadata {
        schema_version: recipe.schema_version,
        employee_id: recipe.employee_id,
        title: recipe.title,
        intent: recipe.intent,
    };
    metadata.validate()?;
    if !(1..=128).contains(&recipe.parts.len()) {
        return Err("形象应有 1 到 128 个部件".into());
    }

    let mut mesh = Mesh::default();
    for (i, part) in recipe.parts.iter().enumerate() {
        part.append(&mut mesh)
            .map_err(|e| format!("第 {} 个部件，{e}", i + 1))?;
        if mesh.vertices.len() > MAX_VERTICES || mesh.triangles.len() > MAX_TRIANGLES {
            return Err("模型过于复杂，请减少部件或路径点".into());
        }
    }
    Ok(Model { metadata, mesh })
}

fn check_center(center: [f32; 3]) -> Result<(), String> {
    if !center.iter().all(|v| v.abs() <= 100.0) {
        return Err("坐标绝对值应不超过 100".into());
    }
    Ok(())
}

fn check_radii(radii: &[f32]) -> Result<(), String> {
    if !radii.iter().all(|r| (0.001..=100.0).contains(r)) {
        return Err("半径应在 0.001 到 100 之间".into());
    }
    Ok(())
}

struct Surface<'a> {
    mesh: &'a mut Mesh,
    center: Vec3,
    rotation: Quat,
    color: [u8; 3],
    gloss: f32,
}

impl Part {
    fn append(&self, mesh: &mut Mesh) -> Result<(), String> {
        check_center(self.center)?;
        if !(0.0..=1.0).contains(&self.gloss) {
            return Err("gloss 应在 0 到 1 之间".into());
        }
        let rgb = self
            .color
            .strip_prefix('#')
            .filter(|s| s.len() == 6 && s.bytes().all(|v| v.is_ascii_hexdigit()))
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .ok_or("颜色格式应为 #RRGGBB")?;
        let [_, r, g, b] = rgb.to_be_bytes();
        if !self.rotation.iter().all(|x| x.is_finite()) {
            return Err("旋转角度无效".into());
        }
        let [x, y, z] = self.rotation.map(|d| (d % 360.0).to_radians());
        let mut surface = Surface {
            mesh,
            center: self.center.into(),
            rotation: Quat::from_rotation_z(z)
                * Quat::from_rotation_y(y)
                * Quat::from_rotation_x(x),
            color: [r, g, b],
            gloss: self.gloss,
        };
        match &self.shape {
            Shape::Ellipsoid { radii } => surface.ellipsoid(*radii, 1.0),
            Shape::Box { radii, exponent } => surface.ellipsoid(*radii, *exponent),
            Shape::Tube { points } => surface.tube(points),
            Shape::Wing { sections } => surface.wing(sections),
            Shape::Prism { radii, sides } => surface.prism(*radii, *sides),
        }
    }
}

impl Surface<'_> {
    fn vertex(&mut self, position: Vec3, normal: Vec3) -> u32 {
        let index = self.mesh.vertices.len() as u32;
        self.mesh.vertices.push(Vertex {
            position: self.center + self.rotation * position,
            normal: self.rotation * normal,
            color: self.color,
            gloss: self.gloss,
        });
        index
    }

    // Rings share their seam and poles. The angular tangent crossed with
    // the longitudinal tangent points outward.
    fn close_rings(&mut self, start: u32, end: u32, sides: u32) {
        let first = start + 1;
        let last = end - sides;
        for i in 0..sides {
            let j = (i + 1) % sides;
            self.mesh.triangles.push([start, first + j, first + i]);
            for ring in (first..last).step_by(sides as usize) {
                let a = ring + i;
                let b = ring + j;
                self.mesh
                    .triangles
                    .extend([[a, b, a + sides], [b, b + sides, a + sides]]);
            }
            self.mesh.triangles.push([last + i, last + j, end]);
        }
    }

    fn ellipsoid(&mut self, radii: [f32; 3], exponent: f32) -> Result<(), String> {
        check_radii(&radii)?;
        if !(0.2..=1.0).contains(&exponent) {
            return Err("exponent 应在 0.2 到 1 之间".into());
        }
        let radii = Vec3::from_array(radii);
        let start = self.vertex(-Vec3::Y * radii, -Vec3::Y);
        let sides = 48;
        for row in 1..24 {
            let (y, r) = (FRAC_PI_2 * (row as f32 / 12.0 - 1.0)).sin_cos();
            for i in 0..sides {
                let (s, c) = (TAU * i as f32 / sides as f32).sin_cos();
                let unit = Vec3::new(r * s, y, r * c);
                let power = |p: f32| {
                    unit.map(|v| {
                        if v.abs() < 1e-6 {
                            0.0
                        } else {
                            v.signum() * v.abs().powf(p)
                        }
                    })
                };
                let position = radii * power(exponent);
                let normal = (power(2.0 - exponent) / radii).normalize();
                self.vertex(position, normal);
            }
        }
        let end = self.vertex(Vec3::Y * radii, Vec3::Y);
        self.close_rings(start, end, sides);
        Ok(())
    }

    fn prism(&mut self, radii: [f32; 3], sides: usize) -> Result<(), String> {
        check_radii(&radii)?;
        if !(3..=12).contains(&sides) {
            return Err("棱柱边数应在 3 到 12 之间".into());
        }
        let [x, y, z] = radii;
        let depth = Vec3::Z * z;
        let polygon: Vec<_> = (0..sides)
            .map(|i| {
                let (s, c) = (TAU * i as f32 / sides as f32).sin_cos();
                Vec3::new(-x * s, y * c, 0.0)
            })
            .collect();
        for (i, &a) in polygon.iter().enumerate() {
            let b = polygon[(i + 1) % sides];
            let n = (b - a).cross(Vec3::Z).normalize();
            let [a, b, c, d] =
                [a - depth, b - depth, b + depth, a + depth].map(|p| self.vertex(p, n));
            self.mesh.triangles.extend([[a, b, c], [a, c, d]]);
        }
        for sign in [-1.0, 1.0] {
            let base = self.mesh.vertices.len() as u32;
            for &p in &polygon {
                self.vertex(p + sign * depth, sign * Vec3::Z);
            }
            for i in 1..sides as u32 - 1 {
                let mut tri = [base, base + i, base + i + 1];
                if sign < 0.0 {
                    tri.reverse();
                }
                self.mesh.triangles.push(tri);
            }
        }
        Ok(())
    }
}
