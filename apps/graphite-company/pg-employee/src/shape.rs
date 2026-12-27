use std::f32::consts::{FRAC_PI_2, TAU};

use glam::{Quat, Vec3};
use serde::Deserialize;

use crate::{Model, glb::Metadata};
use pg_modeler::{Mesh, Part as ModelPart, PbrMaterial, Scene, Vertex};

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
    #[serde(default)]
    name: Option<String>,
    color: String,
    #[serde(default = "default_gloss")]
    gloss: f32,
    #[serde(default)]
    metallic: f32,
    #[serde(default)]
    roughness: Option<f32>,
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
    Cylinder {
        radius: f32,
        height: f32,
        #[serde(default = "default_round_sides")]
        sides: usize,
    },
    Cone {
        radius: f32,
        height: f32,
        #[serde(default = "default_round_sides")]
        sides: usize,
    },
    Torus {
        radius: f32,
        tube: f32,
        #[serde(default = "default_round_sides")]
        sides: usize,
        #[serde(default = "default_round_sides")]
        rings: usize,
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

fn default_round_sides() -> usize {
    24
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

    let mut parts = Vec::new();
    let mut total_vertices = 0usize;
    let mut total_triangles = 0usize;
    for (i, part) in recipe.parts.iter().enumerate() {
        let mut mesh = Mesh::default();
        part.append(&mut mesh)
            .map_err(|e| format!("第 {} 个部件，{e}", i + 1))?;
        total_vertices = total_vertices.saturating_add(mesh.vertices.len());
        total_triangles = total_triangles.saturating_add(mesh.triangles.len());
        if total_vertices > MAX_VERTICES || total_triangles > MAX_TRIANGLES {
            return Err("模型过于复杂，请减少部件或路径点".into());
        }
        let material = part.material(i)?;
        parts.push(ModelPart {
            name: part
                .name
                .clone()
                .unwrap_or_else(|| format!("part-{}", i + 1)),
            material,
            mesh,
        });
    }
    let metadata_value = serde_json::to_value(&metadata).map_err(|error| error.to_string())?;
    let scene = Scene {
        parts,
        extras: metadata_value,
    };
    scene.validate()?;
    Ok(Model { metadata, scene })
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
}

impl Part {
    fn material(&self, index: usize) -> Result<PbrMaterial, String> {
        if !(0.0..=1.0).contains(&self.gloss) {
            return Err("gloss 应在 0 到 1 之间".into());
        }
        if !(0.0..=1.0).contains(&self.metallic) {
            return Err("metallic 应在 0 到 1 之间".into());
        }
        let roughness = self.roughness.unwrap_or(1.0 - self.gloss);
        if !(0.0..=1.0).contains(&roughness) {
            return Err("roughness 应在 0 到 1 之间".into());
        }
        let material =
            PbrMaterial::from_srgb(format!("{index}"), &self.color, self.metallic, roughness)
                .map_err(|error| format!("第 {} 个部件，{error}", index + 1))?;
        Ok(PbrMaterial {
            name: self
                .name
                .clone()
                .unwrap_or_else(|| format!("part-{}", index + 1)),
            ..material
        })
    }

    fn append(&self, mesh: &mut Mesh) -> Result<(), String> {
        check_center(self.center)?;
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
        };
        match &self.shape {
            Shape::Ellipsoid { radii } => surface.ellipsoid(*radii, 1.0),
            Shape::Box { radii, exponent } => surface.ellipsoid(*radii, *exponent),
            Shape::Tube { points } => surface.tube(points),
            Shape::Wing { sections } => surface.wing(sections),
            Shape::Prism { radii, sides } => surface.prism(*radii, *sides),
            Shape::Cylinder {
                radius,
                height,
                sides,
            } => surface.cylinder(*radius, *height, *sides),
            Shape::Cone {
                radius,
                height,
                sides,
            } => surface.cone(*radius, *height, *sides),
            Shape::Torus {
                radius,
                tube,
                sides,
                rings,
            } => surface.torus(*radius, *tube, *sides, *rings),
        }
    }
}

impl Surface<'_> {
    fn vertex(&mut self, position: Vec3, normal: Vec3) -> u32 {
        let index = self.mesh.vertices.len() as u32;
        self.mesh.vertices.push(Vertex {
            position: self.center + self.rotation * position,
            normal: self.rotation * normal,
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

    fn cylinder(&mut self, radius: f32, height: f32, sides: usize) -> Result<(), String> {
        check_radii(&[radius, height])?;
        if !(6..=128).contains(&sides) {
            return Err("圆柱边数应在 6 到 128 之间".into());
        }
        let half = height * 0.5;
        let top = self.vertex(Vec3::Y * half, Vec3::Y);
        let bottom = self.vertex(-Vec3::Y * half, Vec3::NEG_Y);
        let ring = self.mesh.vertices.len() as u32;
        for sign in [-1.0_f32, 1.0] {
            for i in 0..sides {
                let (s, c) = (TAU * i as f32 / sides as f32).sin_cos();
                self.vertex(
                    Vec3::new(radius * s, sign * half, radius * c),
                    Vec3::new(s, 0.0, c),
                );
            }
        }
        let n = sides as u32;
        for i in 0..n {
            let j = (i + 1) % n;
            let bi = ring + i;
            let bj = ring + j;
            let ti = ring + n + i;
            let tj = ring + n + j;
            self.mesh.triangles.extend([[bi, bj, ti], [bj, tj, ti]]);
            self.mesh.triangles.push([bottom, bj, bi]);
            self.mesh.triangles.push([top, ti, tj]);
        }
        Ok(())
    }

    fn cone(&mut self, radius: f32, height: f32, sides: usize) -> Result<(), String> {
        check_radii(&[radius, height])?;
        if !(6..=128).contains(&sides) {
            return Err("圆锥边数应在 6 到 128 之间".into());
        }
        let half = height * 0.5;
        let apex = self.vertex(Vec3::Y * half, Vec3::Y);
        let bottom = self.vertex(-Vec3::Y * half, Vec3::NEG_Y);
        let ring = self.mesh.vertices.len() as u32;
        for i in 0..sides {
            let (s, c) = (TAU * i as f32 / sides as f32).sin_cos();
            let base = Vec3::new(radius * s, -half, radius * c);
            let side = Vec3::new(s * height, radius, c * height).normalize();
            self.vertex(base, side);
        }
        let n = sides as u32;
        for i in 0..n {
            let j = (i + 1) % n;
            self.mesh.triangles.push([ring + i, ring + j, apex]);
            self.mesh.triangles.push([bottom, ring + j, ring + i]);
        }
        Ok(())
    }

    fn torus(&mut self, radius: f32, tube: f32, sides: usize, rings: usize) -> Result<(), String> {
        check_radii(&[radius, tube])?;
        if tube >= radius * 0.95 {
            return Err("圆环 tube 应小于 radius".into());
        }
        if !(6..=128).contains(&sides) || !(6..=128).contains(&rings) {
            return Err("圆环分段数应在 6 到 128 之间".into());
        }
        let start = self.mesh.vertices.len() as u32;
        for u in 0..rings {
            let (su, cu) = (TAU * u as f32 / rings as f32).sin_cos();
            let radial = Vec3::new(su, 0.0, cu);
            let center = radial * radius;
            for v in 0..sides {
                let (sv, cv) = (TAU * v as f32 / sides as f32).sin_cos();
                let normal = (radial * cv + Vec3::Y * sv).normalize();
                self.vertex(center + normal * tube, normal);
            }
        }
        let s = sides as u32;
        let r = rings as u32;
        for u in 0..r {
            let next_u = (u + 1) % r;
            for v in 0..s {
                let next_v = (v + 1) % s;
                let a = start + u * s + v;
                let b = start + u * s + next_v;
                let c = start + next_u * s + v;
                let d = start + next_u * s + next_v;
                self.mesh.triangles.extend([[a, c, b], [b, c, d]]);
            }
        }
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
