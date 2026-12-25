use super::*;
use crate::{sample_recipe, shape};

fn sample() -> Vec<u8> {
    encode(&shape::build(sample_recipe().as_bytes()).unwrap()).unwrap()
}

#[test]
fn standard_gltf_reader_and_model_agree_on_mesh() {
    let bytes = sample();
    let gltf = gltf::Gltf::from_slice(&bytes).unwrap();
    let model = Model::from_glb(&bytes, "GH-9999").unwrap();
    assert_eq!(model.title(), "云朵");
    assert_eq!(model.intent(), "我希望像一朵轻盈的云。");
    assert_eq!(gltf.buffers().len(), 1);
    assert_eq!(gltf.meshes().len(), 1);
    let primitive = gltf.meshes().next().unwrap().primitives().next().unwrap();
    let reader = primitive.reader(|_| gltf.blob.as_deref());
    let mesh = &model.mesh;
    assert!(
        reader
            .read_positions()
            .unwrap()
            .eq(mesh.vertices.iter().map(|v| v.position.to_array()))
    );
    assert!(
        reader
            .read_normals()
            .unwrap()
            .eq(mesh.vertices.iter().map(|v| v.normal.to_array()))
    );
    assert!(
        reader
            .read_colors(0)
            .unwrap()
            .into_rgb_f32()
            .map(|rgb| rgb.map(srgb))
            .eq(mesh.vertices.iter().map(|v| v.color))
    );
    assert!(
        reader
            .read_indices()
            .unwrap()
            .into_u32()
            .eq(mesh.triangles.iter().flatten().copied())
    );
    assert_eq!(encode(&model).unwrap(), bytes);
    assert!((0..=255).all(|c| srgb(linear(c)) == c));
}

#[test]
fn reject_wrong_identity_versions_external_buffers_and_offsets() {
    let bytes = sample();
    assert!(Model::from_glb(&bytes, "GH-7777").is_err());
    for (key, value) in [
        ("/extras/schema_version", json!(2)),
        (
            "/buffers/0",
            json!({"byteLength":1,"uri":"https://example.invalid/model.bin"}),
        ),
        ("/accessors/0/count", json!(u64::MAX)),
        ("/bufferViews/0/byteOffset", json!(4)),
        ("/nodes/0", json!({"mesh":0,"translation":[1,0,0]})),
    ] {
        let mut glb = Glb::from_slice(&bytes).unwrap();
        let mut json: Value = serde_json::from_slice(&glb.json).unwrap();
        *json.pointer_mut(key).unwrap() = value;
        glb.json = json.to_string().into_bytes().into();
        assert!(
            Model::from_glb(&glb.to_vec().unwrap(), "GH-9999").is_err(),
            "{key}"
        );
    }
}

#[test]
fn reject_corrupt_geometry_and_lengths_without_panicking() {
    let bytes = sample();
    let start = bytes.len() - Glb::from_slice(&bytes).unwrap().bin.unwrap().len();
    for (offset, word) in [
        (0, 0),
        (4, 1),
        (8, 1),
        (12, u32::MAX),
        (start, f32::NAN.to_bits()),
        (start + 12, 3f32.to_bits()),
        (start + 24, (-0.1f32).to_bits()),
        (start + 36, f32::INFINITY.to_bits()),
        (bytes.len() - 4, u32::MAX),
    ] {
        let mut invalid = bytes.clone();
        invalid[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        assert!(Model::from_glb(&invalid, "GH-9999").is_err(), "{offset}");
    }
    for n in [0, 1, 11, 12, 27, 28, start, bytes.len() - 1] {
        assert!(Model::from_glb(&bytes[..n], "GH-9999").is_err());
    }
}
