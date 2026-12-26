use glam::Vec3;
use gltf::binary::{Glb, Header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::shape::{MAX_TRIANGLES, MAX_VERTICES};
use crate::{Mesh, Model, Vertex};

#[cfg(test)]
mod tests;

const STRIDE: usize = 40;
pub(super) const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Metadata {
    pub schema_version: u32,
    pub employee_id: String,
    pub title: String,
    pub intent: String,
}

impl Metadata {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err("仅支持形象格式 schema_version 1".into());
        }
        if !self
            .employee_id
            .strip_prefix("GH-")
            .is_some_and(|n| n.len() == 4 && n.bytes().all(|c| c.is_ascii_digit()))
        {
            return Err("工号须为 GH- 加四位数字".into());
        }
        for (value, limit, label) in [(&self.title, 64, "形象名"), (&self.intent, 512, "意愿")]
        {
            if value.trim().is_empty()
                || value.chars().count() > limit
                || value.chars().any(char::is_control)
            {
                return Err(format!("{label}应为 1 到 {limit} 个字符的单行文本"));
            }
        }
        Ok(())
    }
}

fn bounds(mesh: &Mesh) -> [[f32; 3]; 2] {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for vertex in &mesh.vertices {
        min = min.min(vertex.position);
        max = max.max(vertex.position);
    }
    [min.to_array(), max.to_array()]
}

// One closed profile for v1. Loading verifies the entire layout before
// interpreting bytes, including the absence of URIs and node transforms.
fn document(metadata: &Metadata, count: usize, indices: usize, bounds: &Value) -> Value {
    let offset = count * STRIDE;
    let mut extras = json!(metadata);
    extras["bounds"] = bounds.clone();
    json!({
        "asset":{"version":"2.0","generator":"pg-employee"},
        "extras":extras,
        "scene":0,
        "scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{
            "attributes":{"POSITION":0,"NORMAL":1,"COLOR_0":2,"_GLOSS":3},
            "indices":4, "mode":4, "material":0
        }]}],
        "materials":[{"pbrMetallicRoughness":{"metallicFactor":0,"roughnessFactor":0.55}}],
        "buffers":[{"byteLength":offset+indices*4}],
        "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":offset,"byteStride":STRIDE,"target":34962},
            {"buffer":0,"byteOffset":offset,"byteLength":indices*4,"target":34963}
        ],
        "accessors":[
            {"bufferView":0,"byteOffset":0,"componentType":5126,"count":count,"type":"VEC3","min":bounds[0],"max":bounds[1]},
            {"bufferView":0,"byteOffset":12,"componentType":5126,"count":count,"type":"VEC3"},
            {"bufferView":0,"byteOffset":24,"componentType":5126,"count":count,"type":"VEC3"},
            {"bufferView":0,"byteOffset":36,"componentType":5126,"count":count,"type":"SCALAR"},
            {"bufferView":1,"byteOffset":0,"componentType":5125,"count":indices,"type":"SCALAR"}
        ]
    })
}

fn linear(value: u8) -> f32 {
    let s = f32::from(value) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb(value: f32) -> u8 {
    let s = if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

pub(super) fn encode(model: &Model) -> Result<Vec<u8>, String> {
    let mesh = &model.mesh;
    let count = mesh.vertices.len();
    let indices = 3 * mesh.triangles.len();
    let doc = document(&model.metadata, count, indices, &json!(bounds(mesh)));
    let mut bin = Vec::with_capacity(count * STRIDE + indices * 4);
    for v in &mesh.vertices {
        for value in v
            .position
            .to_array()
            .into_iter()
            .chain(v.normal.to_array())
            .chain(v.color.map(linear))
            .chain([v.gloss])
        {
            bin.extend(value.to_le_bytes());
        }
    }
    for index in mesh.triangles.iter().flatten() {
        bin.extend(index.to_le_bytes());
    }
    Glb {
        header: Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: doc.to_string().into_bytes().into(),
        bin: Some(bin.into()),
    }
    .to_vec()
    .map_err(|error| format!("形象编码失败，{error}"))
}

pub(super) fn decode(bytes: &[u8], expected_id: &str) -> Result<Model, String> {
    if !(28..=MAX_BYTES).contains(&bytes.len())
        || bytes[8..12] != (bytes.len() as u32).to_le_bytes()
    {
        return Err("GLB 长度不符或超过 16 MiB".into());
    }
    let glb = Glb::from_slice(bytes).map_err(|e| format!("GLB 文件头或分块无效，{e}"))?;
    let bin = glb.bin.ok_or("GLB 缺少内嵌网格")?;
    if glb.json.len() > 32 * 1024
        || !glb.json.len().is_multiple_of(4)
        || 28 + glb.json.len() + bin.len() != bytes.len()
    {
        return Err("GLB 分块长度无效".into());
    }
    let doc: Value = serde_json::from_slice(&glb.json).map_err(|_| "GLB 描述无效")?;
    let metadata: Metadata =
        serde_json::from_value(doc["extras"].clone()).map_err(|_| "GLB 缺少形象信息")?;
    metadata.validate()?;
    if expected_id != metadata.employee_id {
        return Err("GLB 内的工号与文件工号不一致".into());
    }
    let count = doc["accessors"][0]["count"].as_u64().unwrap_or_default();
    let indices = doc["accessors"][4]["count"].as_u64().unwrap_or_default();
    if !(4..=MAX_VERTICES as u64).contains(&count)
        || !(12..=(3 * MAX_TRIANGLES) as u64).contains(&indices)
        || !indices.is_multiple_of(3)
    {
        return Err("GLB 顶点或三角形数量无效".into());
    }
    let (count, indices) = (count as usize, indices as usize);
    let extent = &doc["extras"]["bounds"];
    let expected: [[f32; 3]; 2] =
        serde_json::from_value(extent.clone()).map_err(|_| "GLB 边界无效")?;
    if count * STRIDE + indices * 4 != bin.len()
        || doc != document(&metadata, count, indices, extent)
    {
        return Err("仅支持本工具生成的自包含 GLB v1，布局不符或含外部资源".into());
    }
    let (vertices, triangles) = bin.split_at(count * STRIDE);
    let mesh = Mesh {
        vertices: vertices
            .as_chunks::<STRIDE>()
            .0
            .iter()
            .map(read_vertex)
            .collect::<Result<_, _>>()?,
        triangles: triangles
            .as_chunks::<12>()
            .0
            .iter()
            .map(|bytes| {
                let words = bytes.as_chunks::<4>().0;
                std::array::from_fn(|i| u32::from_le_bytes(words[i]))
            })
            .collect(),
    };
    if bounds(&mesh) != expected {
        return Err("GLB 顶点与声明的边界不符".into());
    }
    for tri in &mesh.triangles {
        if tri.iter().any(|&i| i as usize >= count) {
            return Err("GLB 顶点索引越界".into());
        }
        let [a, b, c] = tri.map(|i| mesh.vertices[i as usize].position);
        if !(b - a).cross(c - a).length_squared().is_normal() {
            return Err("GLB 包含退化三角形，请检查过小或重合的截面".into());
        }
    }
    Ok(Model { metadata, mesh })
}

fn read_vertex(bytes: &[u8; STRIDE]) -> Result<Vertex, String> {
    let floats = bytes.as_chunks::<4>().0;
    let value = |i: usize| f32::from_le_bytes(floats[i]);
    let position = Vec3::new(value(0), value(1), value(2));
    let normal = Vec3::new(value(3), value(4), value(5));
    let color = [value(6), value(7), value(8)];
    let gloss = value(9);
    if !position.is_finite()
        || position.abs().max_element() > 512.0
        || !normal.is_finite()
        || (normal.length_squared() - 1.0).abs() > 0.001
        || !color
            .iter()
            .chain([&gloss])
            .all(|v| (0.0..=1.0).contains(v))
    {
        return Err("GLB 顶点位置、法线、颜色或光泽无效".into());
    }
    Ok(Vertex {
        position,
        normal,
        color: color.map(srgb),
        gloss,
    })
}
