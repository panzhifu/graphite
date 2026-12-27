use glam::{Mat3, Mat4, Quat, Vec3};
use serde_json::{Value, json};

use crate::{Mesh, Part, PbrMaterial, Scene, Vertex};

const MAX_BYTES: usize = 16 * 1024 * 1024;

fn float_array3(value: Vec3) -> [f32; 3] {
    value.to_array()
}

pub(super) fn encode(scene: &Scene) -> Result<Vec<u8>, String> {
    let mut bin = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();
    let mut materials = Vec::new();
    let mut meshes = Vec::new();
    let mut nodes = Vec::new();

    for (part_index, part) in scene.parts.iter().enumerate() {
        let vertex_offset = bin.len();
        for vertex in &part.mesh.vertices {
            for value in vertex
                .position
                .to_array()
                .into_iter()
                .chain(vertex.normal.to_array())
            {
                bin.extend(value.to_le_bytes());
            }
        }
        let vertex_view = buffer_views.len();
        buffer_views.push(json!({
            "buffer": 0,
            "byteOffset": vertex_offset,
            "byteLength": part.mesh.vertices.len() * 24,
            "byteStride": 24,
            "target": 34962,
        }));
        let pos_accessor = accessors.len();
        let bounds = part.mesh.bounds().ok_or("部件没有顶点")?;
        accessors.push(json!({
            "bufferView": vertex_view,
            "byteOffset": 0,
            "componentType": 5126,
            "count": part.mesh.vertices.len(),
            "type": "VEC3",
            "min": float_array3(bounds[0]),
            "max": float_array3(bounds[1]),
        }));
        let normal_accessor = accessors.len();
        accessors.push(json!({
            "bufferView": vertex_view,
            "byteOffset": 12,
            "componentType": 5126,
            "count": part.mesh.vertices.len(),
            "type": "VEC3",
        }));

        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let index_offset = bin.len();
        for indices in &part.mesh.triangles {
            for index in indices {
                bin.extend(index.to_le_bytes());
            }
        }
        let index_view = buffer_views.len();
        buffer_views.push(json!({
            "buffer": 0,
            "byteOffset": index_offset,
            "byteLength": part.mesh.triangles.len() * 12,
            "target": 34963,
        }));
        let index_accessor = accessors.len();
        accessors.push(json!({
            "bufferView": index_view,
            "componentType": 5125,
            "count": part.mesh.triangles.len() * 3,
            "type": "SCALAR",
        }));

        let material_index = materials.len();
        materials.push(json!({
            "name": part.material.name,
            "pbrMetallicRoughness": {
                "baseColorFactor": part.material.base_color,
                "metallicFactor": part.material.metallic,
                "roughnessFactor": part.material.roughness,
            }
        }));
        let mesh_index = meshes.len();
        meshes.push(json!({
            "name": part.name,
            "primitives": [{
                "attributes": {"POSITION": pos_accessor, "NORMAL": normal_accessor},
                "indices": index_accessor,
                "material": material_index,
                "mode": 4,
            }]
        }));
        nodes.push(json!({
            "name": part.name,
            "mesh": mesh_index,
        }));
        let _ = part_index;
    }
    let node_indices: Vec<u32> = (0..nodes.len() as u32).collect();
    let mut scene_obj = json!({
        "nodes": node_indices,
    });
    if !scene.extras.is_null() {
        scene_obj["extras"] = scene.extras.clone();
    }
    let doc = json!({
        "asset": {"version": "2.0", "generator": "pg-modeler"},
        "scene": 0,
        "scenes": [scene_obj],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": accessors,
        "bufferViews": buffer_views,
        "buffers": [{"byteLength": bin.len()}],
    });
    let mut json_bytes = serde_json::to_vec(&doc).map_err(|error| error.to_string())?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    if total > MAX_BYTES {
        return Err("GLB 超过 16 MiB 限制".into());
    }
    let mut out = Vec::with_capacity(total);
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((json_bytes.len() as u32).to_le_bytes());
    out.extend(0x4E4F534Au32.to_le_bytes());
    out.extend(json_bytes);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004E4942u32.to_le_bytes());
    out.extend(bin);
    Ok(out)
}

fn get_u64(value: &Value, key: &str) -> Result<u64, String> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("glTF 缺少整数字段 {key}"))
}

struct Accessor<'a> {
    doc: &'a Value,
    bin: &'a [u8],
    index: usize,
}

impl<'a> Accessor<'a> {
    fn new(doc: &'a Value, bin: &'a [u8], index: usize) -> Self {
        Self { doc, bin, index }
    }

    fn slice(&self, byte_offset: usize, len: usize) -> Result<&'a [u8], String> {
        let accessors = self.doc["accessors"]
            .as_array()
            .ok_or("glTF accessors 无效")?;
        let accessor = accessors.get(self.index).ok_or("glTF accessor 索引越界")?;
        let view_index = get_u64(accessor, "bufferView")? as usize;
        let views = self.doc["bufferViews"]
            .as_array()
            .ok_or("glTF bufferViews 无效")?;
        let view = views.get(view_index).ok_or("glTF bufferView 越界")?;
        if view.get("buffer").and_then(Value::as_u64) != Some(0) {
            return Err("仅支持内嵌 buffer 0".into());
        }
        let view_offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let accessor_offset = accessor
            .get("byteOffset")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let start = view_offset
            .checked_add(accessor_offset)
            .and_then(|v| v.checked_add(byte_offset))
            .ok_or("accessor 偏移溢出")?;
        let end = start.checked_add(len).ok_or("accessor 长度溢出")?;
        self.bin
            .get(start..end)
            .ok_or_else(|| "accessor 超出二进制块".into())
    }

    fn read_vec3(&self, component_type: Option<u64>, stride: usize) -> Result<Vec<Vec3>, String> {
        let accessors = self.doc["accessors"]
            .as_array()
            .ok_or("glTF accessors 无效")?;
        let accessor = accessors.get(self.index).ok_or("glTF accessor 索引越界")?;
        if accessor.get("type").and_then(Value::as_str) != Some("VEC3") {
            return Err("仅支持 VEC3 accessor".into());
        }
        if accessor.get("componentType").and_then(Value::as_u64) != Some(5126) {
            return Err("仅支持 float accessor".into());
        }
        if let Some(expected) = component_type
            && accessor.get("componentType").and_then(Value::as_u64) != Some(expected)
        {
            return Err("accessor componentType 不符".into());
        }
        let count = get_u64(accessor, "count")? as usize;
        let stride = if stride == 0 { 12 } else { stride };
        let mut values = Vec::with_capacity(count);
        for i in 0..count {
            let bytes = self.slice(i * stride, 12)?;
            let mut f = [0f32; 3];
            for (j, item) in f.iter_mut().enumerate() {
                let word: [u8; 4] = bytes[j * 4..j * 4 + 4].try_into().unwrap();
                *item = f32::from_le_bytes(word);
            }
            values.push(Vec3::from_array(f));
        }
        Ok(values)
    }

    fn read_indices(&self) -> Result<Vec<[u32; 3]>, String> {
        let accessors = self.doc["accessors"]
            .as_array()
            .ok_or("glTF accessors 无效")?;
        let accessor = accessors.get(self.index).ok_or("glTF accessor 索引越界")?;
        if accessor.get("type").and_then(Value::as_str) != Some("SCALAR") {
            return Err("indices accessor 必须为 SCALAR".into());
        }
        let component = accessor.get("componentType").and_then(Value::as_u64);
        let count = get_u64(accessor, "count")? as usize;
        if !count.is_multiple_of(3) {
            return Err("indices 数量不是 3 的倍数".into());
        }
        let mut raw = Vec::with_capacity(count);
        match component {
            Some(5125) => {
                for i in 0..count {
                    let bytes = self.slice(i * 4, 4)?;
                    raw.push(u32::from_le_bytes(bytes.try_into().unwrap()));
                }
            }
            Some(5123) => {
                for i in 0..count {
                    let bytes = self.slice(i * 2, 2)?;
                    raw.push(u16::from_le_bytes(bytes.try_into().unwrap()) as u32);
                }
            }
            Some(5121) => {
                for i in 0..count {
                    raw.push(self.slice(i, 1)?[0] as u32);
                }
            }
            _ => return Err("不支持的 indices componentType".into()),
        }
        Ok(raw.as_chunks::<3>().0.to_vec())
    }

    fn stride(&self) -> Result<usize, String> {
        let accessors = self.doc["accessors"]
            .as_array()
            .ok_or("glTF accessors 无效")?;
        let accessor = accessors.get(self.index).ok_or("glTF accessor 索引越界")?;
        let view_index = get_u64(accessor, "bufferView")? as usize;
        let views = self.doc["bufferViews"]
            .as_array()
            .ok_or("glTF bufferViews 无效")?;
        let view = views.get(view_index).ok_or("glTF bufferView 越界")?;
        Ok(view
            .get("byteStride")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(12))
    }
}

fn node_matrix(node: &Value) -> Result<Mat4, String> {
    if let Some(matrix) = node.get("matrix").and_then(Value::as_array) {
        if matrix.len() != 16 || !matrix.iter().all(|v| v.is_f64() || v.is_i64()) {
            return Err("node matrix 无效".into());
        }
        let mut values = [0f32; 16];
        for (i, item) in matrix.iter().enumerate() {
            values[i] = item.as_f64().unwrap_or(0.0) as f32;
        }
        return Ok(Mat4::from_cols_array(&values));
    }
    let translation = node
        .get("translation")
        .and_then(Value::as_array)
        .map(|values| {
            if values.len() == 3 {
                Vec3::new(
                    values[0].as_f64().unwrap_or(0.0) as f32,
                    values[1].as_f64().unwrap_or(0.0) as f32,
                    values[2].as_f64().unwrap_or(0.0) as f32,
                )
            } else {
                Vec3::ZERO
            }
        })
        .unwrap_or(Vec3::ZERO);
    let rotation = node
        .get("rotation")
        .and_then(Value::as_array)
        .and_then(|values| {
            (values.len() == 4).then(|| {
                Quat::from_xyzw(
                    values[0].as_f64().unwrap_or(0.0) as f32,
                    values[1].as_f64().unwrap_or(0.0) as f32,
                    values[2].as_f64().unwrap_or(0.0) as f32,
                    values[3].as_f64().unwrap_or(1.0) as f32,
                )
            })
        })
        .unwrap_or(Quat::IDENTITY);
    let scale = node
        .get("scale")
        .and_then(Value::as_array)
        .map(|values| {
            if values.len() == 3 {
                Vec3::new(
                    values[0].as_f64().unwrap_or(1.0) as f32,
                    values[1].as_f64().unwrap_or(1.0) as f32,
                    values[2].as_f64().unwrap_or(1.0) as f32,
                )
            } else {
                Vec3::ONE
            }
        })
        .unwrap_or(Vec3::ONE);
    Ok(Mat4::from_scale_rotation_translation(
        scale,
        rotation,
        translation,
    ))
}

fn material_of(doc: &Value, index: usize) -> Result<PbrMaterial, String> {
    let Some(material) = doc["materials"].as_array().and_then(|m| m.get(index)) else {
        return Ok(PbrMaterial::default());
    };
    let pbr = &material["pbrMetallicRoughness"];
    let mut base_color = [1.0f32; 4];
    if let Some(values) = pbr.get("baseColorFactor").and_then(Value::as_array) {
        if values.len() != 4 {
            return Err("baseColorFactor 必须包含 4 个分量".into());
        }
        for (i, value) in values.iter().enumerate() {
            base_color[i] = value.as_f64().ok_or("baseColorFactor 无效")? as f32;
        }
    }
    let metallic = pbr
        .get("metallicFactor")
        .and_then(Value::as_f64)
        .unwrap_or(1.0) as f32;
    let roughness = pbr
        .get("roughnessFactor")
        .and_then(Value::as_f64)
        .unwrap_or(1.0) as f32;
    let material = PbrMaterial {
        name: material
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("material")
            .to_owned(),
        base_color,
        metallic,
        roughness,
    };
    material.validate()?;
    Ok(material)
}

pub(super) fn decode(bytes: &[u8]) -> Result<Scene, String> {
    if bytes.len() < 20 || bytes.len() > MAX_BYTES || &bytes[0..4] != b"glTF" {
        return Err("不是有效的 GLB 文件".into());
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let total = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if version != 2 || total != bytes.len() {
        return Err("仅支持 glTF 2.0 GLB".into());
    }
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    if bytes[16..20] != [0x4A, 0x53, 0x4F, 0x4E] || json_len % 4 != 0 {
        return Err("GLB JSON 分块无效".into());
    }
    let json_end = 20usize.checked_add(json_len).ok_or("GLB 长度溢出")?;
    let json: Value =
        serde_json::from_slice(&bytes[20..json_end]).map_err(|e| format!("glTF JSON 无效：{e}"))?;
    if json.pointer("/asset/version").and_then(Value::as_str) != Some("2.0") {
        return Err("glTF asset.version 必须为 2.0".into());
    }
    let bin_start = json_end + 8;
    if bin_start > bytes.len() || bytes[json_end + 4..bin_start] != [0x42, 0x49, 0x4E, 0x00] {
        return Err("GLB 缺少 BIN 分块".into());
    }
    let bin_len = u32::from_le_bytes(bytes[json_end..json_end + 4].try_into().unwrap()) as usize;
    let bin_end = bin_start.checked_add(bin_len).ok_or("GLB BIN 长度溢出")?;
    if bin_end != bytes.len() {
        return Err("GLB BIN 分块长度不符".into());
    }
    let bin = &bytes[bin_start..bin_end];
    if json["buffers"].as_array().map(Vec::len) != Some(1)
        || json["buffers"][0].get("uri").is_some()
        || get_u64(&json["buffers"][0], "byteLength")? as usize > bin.len()
    {
        return Err("仅支持单内嵌 buffer 的 GLB".into());
    }
    let scene_index = json.get("scene").and_then(Value::as_u64).unwrap_or(0) as usize;
    let scene_doc = json["scenes"]
        .as_array()
        .and_then(|scenes| scenes.get(scene_index))
        .ok_or("glTF 缺少 scene")?;
    let extras = scene_doc.get("extras").cloned().unwrap_or(Value::Null);
    let node_ids: Vec<usize> = scene_doc["nodes"]
        .as_array()
        .ok_or("scene.nodes 无效")?
        .iter()
        .filter_map(Value::as_u64)
        .map(|v| v as usize)
        .collect();
    let mut nodes = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in node_ids {
        collect_node(&json, id, Mat4::IDENTITY, &mut nodes, &mut seen)?;
    }
    let mut parts = Vec::new();
    for (node_name, mesh_index, world) in nodes {
        let mesh_doc = json["meshes"]
            .as_array()
            .and_then(|meshes| meshes.get(mesh_index))
            .ok_or("glTF mesh 索引越界")?;
        for (prim_index, primitive) in mesh_doc["primitives"]
            .as_array()
            .ok_or("glTF primitives 无效")?
            .iter()
            .enumerate()
        {
            let mode = primitive.get("mode").and_then(Value::as_u64).unwrap_or(4);
            if mode != 4 {
                return Err("仅支持三角形 primitive".into());
            }
            let attributes = primitive
                .get("attributes")
                .ok_or("primitive 缺少 attributes")?;
            let pos_index = get_u64(attributes, "POSITION")? as usize;
            let pos_accessor = Accessor::new(&json, bin, pos_index);
            let stride = pos_accessor.stride()?;
            let positions = pos_accessor.read_vec3(Some(5126), stride)?;
            let normals =
                if let Some(normal_index) = attributes.get("NORMAL").and_then(Value::as_u64) {
                    let normal_accessor = Accessor::new(&json, bin, normal_index as usize);
                    let normal_stride = normal_accessor.stride()?;
                    normal_accessor.read_vec3(Some(5126), normal_stride)?
                } else {
                    vec![Vec3::Z; positions.len()]
                };
            if normals.len() != positions.len() {
                return Err("NORMAL 数量与 POSITION 不一致".into());
            }
            let index_accessor_index = primitive
                .get("indices")
                .and_then(Value::as_u64)
                .ok_or("仅支持带 indices 的 primitive")?
                as usize;
            let triangles = Accessor::new(&json, bin, index_accessor_index).read_indices()?;
            let material = material_of(
                &json,
                primitive
                    .get("material")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize,
            )?;
            let identity = world.abs_diff_eq(Mat4::IDENTITY, 1e-6);
            let normal_matrix = Mat3::from_mat4(world).inverse().transpose();
            let vertices = positions
                .into_iter()
                .zip(normals)
                .map(|(position, normal)| {
                    if identity {
                        Vertex { position, normal }
                    } else {
                        let p = world.transform_point3(position);
                        let n = normal_matrix * normal;
                        Vertex {
                            position: p,
                            normal: n.try_normalize().unwrap_or(Vec3::Y),
                        }
                    }
                })
                .collect();
            let name = if mesh_doc["primitives"].as_array().map(Vec::len) == Some(1) {
                node_name.clone()
            } else {
                format!("{node_name}.{prim_index}")
            };
            parts.push(Part {
                name,
                material: material.clone(),
                mesh: Mesh {
                    vertices,
                    triangles,
                },
            });
        }
    }
    Ok(Scene { parts, extras })
}

fn collect_node(
    json: &Value,
    id: usize,
    parent: Mat4,
    out: &mut Vec<(String, usize, Mat4)>,
    seen: &mut std::collections::HashSet<usize>,
) -> Result<(), String> {
    if !seen.insert(id) {
        return Err("glTF 节点存在循环引用".into());
    }
    let node = json["nodes"]
        .as_array()
        .and_then(|nodes| nodes.get(id))
        .ok_or("glTF node 索引越界")?;
    let world = parent * node_matrix(node)?;
    if let Some(mesh) = node.get("mesh").and_then(Value::as_u64) {
        out.push((
            node.get("name")
                .and_then(Value::as_str)
                .unwrap_or("part")
                .to_owned(),
            mesh as usize,
            world,
        ));
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            let child = child.as_u64().ok_or("node.children 无效")? as usize;
            collect_node(json, child, world, out, seen)?;
        }
    }
    Ok(())
}
