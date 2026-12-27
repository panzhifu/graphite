//! Generic native modeling kernel: PBR scene data, standard glTF 2.0 GLB
//! encoding/decoding, and deterministic CPU rendering.

use glam::Vec3;
use serde_json::Value;

mod glb;
mod render;

pub const MAX_VERTICES: usize = 200_000;
pub const MAX_TRIANGLES: usize = 400_000;
pub const MAX_PARTS: usize = 128;
pub const MAX_SIDE: u32 = 1_536;

#[derive(Debug, Clone, PartialEq)]
pub struct PbrMaterial {
    pub name: String,
    /// Linear RGBA base color factor.
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
}

impl Default for PbrMaterial {
    fn default() -> Self {
        Self {
            name: "material".into(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            metallic: 0.0,
            roughness: 0.6,
        }
    }
}

impl PbrMaterial {
    pub fn from_srgb(
        name: impl Into<String>,
        hex: &str,
        metallic: f32,
        roughness: f32,
    ) -> Result<Self, String> {
        let rgb = parse_hex(hex)?;
        let linear = rgb.map(srgb_to_linear);
        Self::validate_values(linear, metallic, roughness)?;
        Ok(Self {
            name: name.into(),
            base_color: [linear[0], linear[1], linear[2], 1.0],
            metallic,
            roughness,
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self
            .base_color
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err("PBR baseColorFactor 无效".into());
        }
        Self::validate_values([0.0; 3], self.metallic, self.roughness)
    }

    fn validate_values(_color: [f32; 3], metallic: f32, roughness: f32) -> Result<(), String> {
        if !(0.0..=1.0).contains(&metallic) || !(0.0..=1.0).contains(&roughness) {
            return Err("PBR metallic/roughness 应在 0 到 1 之间".into());
        }
        Ok(())
    }
}

fn parse_hex(color: &str) -> Result<[f32; 3], String> {
    let rgb = color
        .strip_prefix('#')
        .filter(|s| s.len() == 6 && s.bytes().all(|v| v.is_ascii_hexdigit()))
        .and_then(|s| u32::from_str_radix(s, 16).ok())
        .ok_or("颜色格式应为 #RRGGBB")?;
    let [_, r, g, b] = rgb.to_be_bytes();
    Ok([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0])
}

pub fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub triangles: Vec<[u32; 3]>,
}

impl Mesh {
    pub fn bounds(&self) -> Option<[Vec3; 2]> {
        let first = self.vertices.first()?.position;
        let mut min = first;
        let mut max = first;
        for vertex in &self.vertices {
            min = min.min(vertex.position);
            max = max.max(vertex.position);
        }
        Some([min, max])
    }

    pub fn signed_volume(&self) -> f32 {
        let mut volume = 0.0;
        for triangle in &self.triangles {
            let [a, b, c] = triangle.map(|i| self.vertices[i as usize].position);
            volume += (b - a).cross(c - a).dot(a);
        }
        volume / 6.0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub name: String,
    pub material: PbrMaterial,
    pub mesh: Mesh,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub parts: Vec<Part>,
    pub extras: Value,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            extras: Value::Null,
        }
    }
}

impl Scene {
    pub fn validate(&self) -> Result<(), String> {
        if self.parts.is_empty() || self.parts.len() > MAX_PARTS {
            return Err(format!("模型应有 1 到 {MAX_PARTS} 个部件"));
        }
        let mut vertices = 0usize;
        let mut triangles = 0usize;
        for part in &self.parts {
            part.material.validate()?;
            if part.mesh.vertices.is_empty() || part.mesh.triangles.is_empty() {
                return Err(format!("部件「{}」没有几何数据", part.name));
            }
            vertices = vertices.saturating_add(part.mesh.vertices.len());
            triangles = triangles.saturating_add(part.mesh.triangles.len());
            if vertices > MAX_VERTICES || triangles > MAX_TRIANGLES {
                return Err("模型过于复杂，请减少部件或细分数量".into());
            }
            for vertex in &part.mesh.vertices {
                if !vertex.position.is_finite() || !vertex.normal.is_finite() {
                    return Err(format!("部件「{}」包含无效顶点", part.name));
                }
            }
            for tri in &part.mesh.triangles {
                if tri.iter().any(|&i| i as usize >= part.mesh.vertices.len()) {
                    return Err(format!("部件「{}」索引越界", part.name));
                }
                let [a, b, c] = tri.map(|i| part.mesh.vertices[i as usize].position);
                if !(b - a).cross(c - a).length_squared().is_normal() {
                    return Err(format!("部件「{}」包含退化三角形", part.name));
                }
            }
        }
        Ok(())
    }

    pub fn diagnostics(&self) -> serde_json::Value {
        let mut parts = Vec::new();
        let mut warnings = Vec::new();
        let mut part_bounds = Vec::new();
        for part in &self.parts {
            let bounds = part.mesh.bounds();
            part_bounds.push((part.name.clone(), bounds));
            let mut edges: std::collections::HashMap<(u32, u32), u32> =
                std::collections::HashMap::new();
            for tri in &part.mesh.triangles {
                for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                    let key = (a.min(b), a.max(b));
                    *edges.entry(key).or_default() += 1;
                }
            }
            let boundary = edges.values().filter(|&&count| count == 1).count();
            let non_manifold = edges.values().filter(|&&count| count > 2).count();
            let watertight = boundary == 0 && non_manifold == 0;
            let volume = part.mesh.signed_volume();
            let mut part_warnings = Vec::new();
            if !watertight {
                part_warnings.push(format!(
                    "open or non-manifold mesh (boundary_edges={boundary}, non_manifold_edges={non_manifold})"
                ));
            }
            if volume <= 0.0 {
                part_warnings.push("non-positive or inverted volume".into());
            }
            for warning in &part_warnings {
                warnings.push(format!("{}: {warning}", part.name));
            }
            parts.push(serde_json::json!({
                "name": part.name,
                "material": {
                    "name": part.material.name,
                    "base_color": part.material.base_color,
                    "metallic": part.material.metallic,
                    "roughness": part.material.roughness,
                },
                "vertices": part.mesh.vertices.len(),
                "triangles": part.mesh.triangles.len(),
                "bbox": bounds.map(|[min, max]| [
                    min.to_array().map(|v| (v * 1000.0).round() / 1000.0),
                    max.to_array().map(|v| (v * 1000.0).round() / 1000.0),
                ]),
                "volume": ((volume * 10000.0).round() / 10000.0),
                "watertight": watertight,
                "boundary_edges": boundary,
                "non_manifold_edges": non_manifold,
                "warnings": part_warnings,
            }));
        }
        for i in 0..part_bounds.len() {
            for j in i + 1..part_bounds.len() {
                let (Some([amin, amax]), Some([bmin, bmax])) = (part_bounds[i].1, part_bounds[j].1)
                else {
                    continue;
                };
                let gap = Vec3::new(
                    (amin.x - bmax.x).max(bmin.x - amax.x).max(0.0),
                    (amin.y - bmax.y).max(bmin.y - amax.y).max(0.0),
                    (amin.z - bmax.z).max(bmin.z - amax.z).max(0.0),
                )
                .length();
                if gap > 0.0 && gap < 0.03 {
                    warnings.push(format!(
                        "parts {} and {} almost touch (gap {:.4})",
                        part_bounds[i].0, part_bounds[j].0, gap
                    ));
                }
            }
        }
        serde_json::json!({
            "parts": parts,
            "bounds": self.bounds().map(|[min, max]| [
                min.to_array().map(|v| (v * 1000.0).round() / 1000.0),
                max.to_array().map(|v| (v * 1000.0).round() / 1000.0),
            ]),
            "warnings": warnings,
        })
    }

    pub fn bounds(&self) -> Option<[Vec3; 2]> {
        let mut result: Option<[Vec3; 2]> = None;
        for part in &self.parts {
            let Some([min, max]) = part.mesh.bounds() else {
                continue;
            };
            result = Some(match result {
                Some([a, b]) => [a.min(min), b.max(max)],
                None => [min, max],
            });
        }
        result
    }

    pub fn to_glb(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        glb::encode(self)
    }

    pub fn from_glb(bytes: &[u8]) -> Result<Self, String> {
        let scene = glb::decode(bytes)?;
        scene.validate()?;
        Ok(scene)
    }

    /// Render the scene at `side` px square with yaw rotation in radians.
    /// Returns straight-alpha RGBA8.
    pub fn render(&self, side: u32, yaw: f32) -> Result<Vec<u8>, String> {
        self.validate()?;
        render::render(self, side, yaw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Part {
        Part {
            name: "body".into(),
            material: PbrMaterial {
                name: "red".into(),
                base_color: [0.8, 0.05, 0.05, 1.0],
                metallic: 0.0,
                roughness: 0.5,
            },
            mesh: Mesh {
                vertices: vec![
                    Vertex {
                        position: Vec3::new(-1., -1., -1.),
                        normal: Vec3::NEG_Z,
                    },
                    Vertex {
                        position: Vec3::new(1., -1., -1.),
                        normal: Vec3::NEG_Z,
                    },
                    Vertex {
                        position: Vec3::new(1., 1., -1.),
                        normal: Vec3::NEG_Z,
                    },
                    Vertex {
                        position: Vec3::new(-1., 1., -1.),
                        normal: Vec3::NEG_Z,
                    },
                    Vertex {
                        position: Vec3::new(-1., -1., 1.),
                        normal: Vec3::Z,
                    },
                    Vertex {
                        position: Vec3::new(1., -1., 1.),
                        normal: Vec3::Z,
                    },
                    Vertex {
                        position: Vec3::new(1., 1., 1.),
                        normal: Vec3::Z,
                    },
                    Vertex {
                        position: Vec3::new(-1., 1., 1.),
                        normal: Vec3::Z,
                    },
                ],
                triangles: vec![
                    [0, 1, 2],
                    [0, 2, 3],
                    [4, 6, 5],
                    [4, 7, 6],
                    [0, 4, 5],
                    [0, 5, 1],
                    [3, 2, 6],
                    [3, 6, 7],
                    [0, 3, 7],
                    [0, 7, 4],
                    [1, 5, 6],
                    [1, 6, 2],
                ],
            },
        }
    }

    #[test]
    fn standard_glb_round_trips_pbr_scene() {
        let scene = Scene {
            parts: vec![cube()],
            extras: serde_json::json!({"employee_id":"GH-0001","schema_version":2}),
        };
        let bytes = scene.to_glb().unwrap();
        let loaded = Scene::from_glb(&bytes).unwrap();
        assert_eq!(loaded, scene);
        let json_start = 20;
        let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let doc: Value = serde_json::from_slice(&bytes[json_start..json_start + len]).unwrap();
        assert_eq!(doc["asset"]["version"], "2.0");
        assert_eq!(
            doc["materials"][0]["pbrMetallicRoughness"]["metallicFactor"],
            0.0
        );
    }

    #[test]
    fn renders_visible_pixels() {
        let scene = Scene {
            parts: vec![cube()],
            extras: Value::Null,
        };
        let rgba = scene.render(64, 0.0).unwrap();
        assert_eq!(rgba.len(), 64 * 64 * 4);
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[3] > 0 && px[0] > px[2])
        );
    }
}
