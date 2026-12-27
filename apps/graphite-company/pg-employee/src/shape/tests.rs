use std::collections::HashMap;

use serde_json::{Value, json};

use super::build;
use crate::sample_recipe;

fn recipe() -> Value {
    serde_json::from_str(sample_recipe()).unwrap()
}

#[test]
fn every_surface_is_closed_with_outward_unit_normals() {
    let mut input = recipe();
    for part in recipe()["parts"].as_array().unwrap() {
        input["parts"] = json!([part]);
        let model = build(input.to_string().as_bytes()).unwrap();
        let mesh = &model.scene.parts[0].mesh;
        let mut edges = HashMap::new();
        let mut volume = 0.0;
        for indices in &mesh.triangles {
            let [a, b, c] = indices.map(|i| mesh.vertices[i as usize]);
            let face = (b.position - a.position).cross(c.position - a.position);
            volume += face.dot(a.position);
            assert!(
                face.dot(a.normal + b.normal + c.normal) > 0.0,
                "{part}: {indices:?}"
            );
            for (v, w) in [(a, b), (b, c), (c, a)] {
                assert!(v.normal.is_normalized());
                let edge = [v, w].map(|v| v.position.to_array().map(f32::to_bits));
                *edges.entry(edge).or_insert(0) += 1;
            }
        }
        assert!(volume > 0.0);
        for (&[a, b], &count) in &edges {
            assert_eq!(count, 1);
            assert_eq!(edges.get(&[b, a]), Some(&1));
        }
    }
}

#[test]
fn color_rotation_translation_and_roundness_are_applied() {
    let mut input = recipe();
    input["parts"] = json!([{
        "kind":"box", "exponent":0.2, "color":"#030aFF",
        "center":[1,2,3], "radii":[1,2,3], "rotation":[0,0,90], "gloss":1
    }]);
    let model = build(input.to_string().as_bytes()).unwrap();
    let part = &model.scene.parts[0];
    let v = &part.mesh.vertices[0];
    assert!(v.position.abs_diff_eq(glam::Vec3::new(3.0, 2.0, 3.0), 1e-5));
    assert!(v.normal.abs_diff_eq(glam::Vec3::X, 1e-5));
    let expected = [3.0 / 255.0, 10.0 / 255.0, 255.0 / 255.0].map(pg_modeler::srgb_to_linear);
    assert!((part.material.base_color[0] - expected[0]).abs() < 1e-5);
    assert!((part.material.base_color[1] - expected[1]).abs() < 1e-5);
    assert!((part.material.base_color[2] - expected[2]).abs() < 1e-5);
    assert!((part.material.roughness - 0.0).abs() < 1e-5);
    assert!(
        part.mesh
            .vertices
            .iter()
            .any(|v| v.position.x > 2.7 && v.position.y > 2.8 && v.position.z > 5.4)
    );
}

#[test]
fn reject_invalid_recipes_before_publication() {
    for (path, value) in [
        ("/schema_version", json!(1)),
        ("/employee_id", json!("GH-../x")),
        ("/employee_id", json!("GH-１２３４")),
        ("/title", json!(" ")),
        ("/intent", json!("云".repeat(513))),
        ("/parts/0/color", json!("#00000Z")),
        ("/parts/0/gloss", json!(1.01)),
        ("/parts/0/gloss", Value::Null),
        ("/parts/0/radii/0", json!(0)),
        ("/parts/0/center/2", json!(101)),
        ("/parts/1/exponent", json!(0.1)),
        ("/parts/2/points", json!([[0, 0, 1, 1], [0, 0, 1, 2]])),
        ("/parts/3/sections/2/0", json!(-2)),
        ("/parts/4/sides", json!(2)),
        ("/parts", json!([])),
    ] {
        let mut input = recipe();
        *input.pointer_mut(path).unwrap() = value;
        assert!(build(input.to_string().as_bytes()).is_err(), "{path}");
    }
    let mut input = recipe();
    input["parts"][0]["url"] = json!("remote");
    assert!(build(input.to_string().as_bytes()).is_err());
    input["parts"] = json!(vec![recipe()["parts"][0].clone(); 129]);
    assert!(build(input.to_string().as_bytes()).is_err());
}

#[test]
fn geometry_budget_limits_long_sweeps() {
    let mut input = recipe();
    let sections: Vec<_> = (0..64).map(|i| [i, 0, 0, 1, 1]).collect();
    let wing = json!({"kind":"wing","color":"#112233","sections":sections});
    input["parts"] = json!(vec![wing; 11]);
    assert!(
        build(input.to_string().as_bytes())
            .unwrap_err()
            .contains("过于复杂")
    );
}

#[test]
fn cylinder_cone_and_torus_are_closed_solids() {
    for shape in [
        json!({"kind":"cylinder","color":"#AABBCC","radius":0.5,"height":1.5,"sides":16}),
        json!({"kind":"cone","color":"#AABBCC","radius":0.5,"height":1.2,"sides":16}),
        json!({"kind":"torus","color":"#AABBCC","radius":0.8,"tube":0.2,"sides":16,"rings":16}),
    ] {
        let mut input = recipe();
        input["parts"] = json!([shape]);
        let model = build(input.to_string().as_bytes()).unwrap();
        let part = &model.scene.parts[0];
        let diag = model.scene.diagnostics();
        assert_eq!(diag["parts"][0]["watertight"], true, "{diag}");
        assert!(part.mesh.signed_volume() > 0.0, "{diag}");
    }
}
