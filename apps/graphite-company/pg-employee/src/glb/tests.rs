use super::*;
use crate::{Model, sample_recipe, shape};

fn sample() -> (Model, Vec<u8>) {
    let model = shape::build(sample_recipe().as_bytes()).unwrap();
    let bytes = encode(&model).unwrap();
    (model, bytes)
}

#[test]
fn standard_pbr_glb_round_trips_avatar_metadata() {
    let (model, bytes) = sample();
    let decoded = Model::from_glb(&bytes, &model.metadata.employee_id).unwrap();
    assert_eq!(decoded.title(), model.title());
    assert_eq!(decoded.intent(), model.intent());
    assert_eq!(decoded.scene, model.scene);
    let loaded = pg_modeler::Scene::from_glb(&bytes).unwrap();
    assert_eq!(loaded.parts.len(), model.scene.parts.len());
}

#[test]
fn rejects_wrong_identity_and_truncated_bytes() {
    let (model, bytes) = sample();
    assert!(Model::from_glb(&bytes, "GH-7777").is_err());
    for n in [0, 4, 12, 20, bytes.len() - 1] {
        assert!(Model::from_glb(&bytes[..n], &model.metadata.employee_id).is_err());
    }
}

#[test]
fn rejects_corrupted_glb_chunk() {
    let (model, mut bytes) = sample();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    assert!(Model::from_glb(&bytes, &model.metadata.employee_id).is_err());
}
