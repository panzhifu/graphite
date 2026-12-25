use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::Vec3;

use super::{MAX_SIDE, render};
use crate::{Mesh, Vertex};

fn triangle(z: f32, color: [u8; 3]) -> [Vertex; 3] {
    [(-1., -1.), (1., -1.), (0., 1.)].map(|(x, y)| Vertex {
        position: Vec3::new(x, y, z),
        normal: if z >= 0. { Vec3::Z } else { Vec3::NEG_Z },
        color,
        gloss: 0.1,
    })
}

fn layers() -> Mesh {
    Mesh {
        vertices: [
            triangle(0.25, [240, 30, 10]),
            triangle(-0.25, [10, 40, 245]),
        ]
        .concat(),
        triangles: vec![[0, 1, 2], [5, 4, 3]],
    }
}

fn pixel(rgba: &[u8], x: usize, y: usize) -> &[u8] {
    let start = (64 * y + x) * 4;
    &rgba[start..start + 4]
}

#[test]
fn nearest_face_wins_regardless_of_submission_order_and_swaps_on_turn() -> Result<(), String> {
    let mut mesh = layers();
    let front = render(&mesh, 64, 0.)?;
    let back = render(&mesh, 64, PI)?;
    for (img, channel) in [(&front, 0), (&back, 2)] {
        let p = pixel(img, 32, 32);
        assert_eq!(p[3], 255);
        assert!(p[channel] > 190 && p[2 - channel] < 65, "{p:?}");
    }
    mesh.triangles.reverse();
    assert_eq!(front, render(&mesh, 64, 0.)?);
    assert_eq!(back, render(&mesh, 64, PI)?);
    Ok(())
}

#[test]
fn intersecting_faces_resolve_depth_at_each_pixel() -> Result<(), String> {
    let mut mesh = layers();
    for (i, v) in mesh.vertices.iter_mut().enumerate() {
        let slope = if i < 3 { 1. } else { -1. };
        v.position.z = slope * v.position.x;
        v.normal = Vec3::new(-slope, 0., 1.).normalize();
    }
    let image = render(&mesh, 64, 0.)?;
    assert!(pixel(&image, 25, 35)[2] > 190);
    assert!(pixel(&image, 39, 35)[0] > 190);
    Ok(())
}

#[test]
fn silhouette_keeps_straight_rgb_and_background_is_clear() -> Result<(), String> {
    let mesh = Mesh {
        vertices: triangle(0., [20, 220, 40]).to_vec(),
        triangles: vec![[0, 1, 2]],
    };
    let rgba = render(&mesh, 64, 0.)?;
    assert_eq!(rgba.len(), 64 * 64 * 4);
    assert_eq!(pixel(&rgba, 0, 0), [0; 4]);
    let mut edges = 0;
    for &p in rgba.as_chunks::<4>().0 {
        if p[3] == 0 {
            assert_eq!(p, [0; 4]);
        }
        if (1..128).contains(&p[3]) {
            assert!(p[1] > 170, "dark fringe {p:?}");
            edges += 1;
        }
    }
    assert!(edges > 8);
    Ok(())
}

#[test]
fn thin_model_has_clear_margins_and_fixed_scale_through_a_turn() -> Result<(), String> {
    let mut mesh = layers();
    for v in &mut mesh.vertices {
        v.position = v.position * Vec3::new(4., 0.65, 2.) + Vec3::new(35., -12., 9.);
    }
    let mut widths = Vec::new();
    for step in 0..24 {
        let rgba = render(&mesh, 64, TAU * step as f32 / 24.)?;
        let mut left = 64;
        let mut right = 0;
        for (i, p) in rgba
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, p)| p[3] > 0)
        {
            let (x, y) = (i % 64, i / 64);
            assert!(
                (2..62).contains(&x) && (2..62).contains(&y),
                "clipped at {step} {x} {y} {p:?}"
            );
            left = left.min(x);
            right = right.max(x);
        }
        widths.push((left, right));
    }
    assert!(widths[0].1 - widths[0].0 >= 55);
    assert_eq!(widths[0], widths[12]);
    assert!(widths[5].1 - widths[5].0 < 26);
    // Exactly edge-on faces have no area.
    assert!(render(&mesh, 64, FRAC_PI_2)?.iter().all(|&b| b == 0));
    Ok(())
}

#[test]
fn glossy_surface_has_a_local_highlight() -> Result<(), String> {
    let mut mesh = Mesh {
        vertices: triangle(0., [25, 25, 25]).to_vec(),
        triangles: vec![[0, 1, 2]],
    };
    for v in &mut mesh.vertices {
        v.normal = Vec3::new(-0.27 + v.position.x * 0.55, 0.55, 0.79).normalize();
        v.gloss = 0.;
    }
    let matte = render(&mesh, 64, 0.)?;
    for v in &mut mesh.vertices {
        v.gloss = 1.;
    }
    let shiny = render(&mesh, 64, 0.)?;
    assert!(pixel(&shiny, 32, 32)[0] > 220);
    assert!(pixel(&matte, 32, 32)[0] < 110);
    assert!(pixel(&shiny, 14, 47)[0] < 125);
    Ok(())
}

#[test]
fn nearby_overlap_darkens_only_the_seam() -> Result<(), String> {
    let mut mesh = Mesh {
        vertices: triangle(0., [180; 3]).to_vec(),
        triangles: vec![[0, 1, 2]],
    };
    let surface = render(&mesh, 64, 0.)?;
    mesh.vertices.extend(triangle(0.10, [180; 3]).map(|mut v| {
        v.position.x = (v.position.x + 1.) * 0.35;
        v.position.y *= 0.5;
        v
    }));
    mesh.triangles.push([3, 4, 5]);
    let contact = render(&mesh, 64, 0.)?;
    let base = pixel(&surface, 36, 32)[0];
    assert!(pixel(&contact, 36, 32)[0] + 4 < base);
    assert_eq!(pixel(&surface, 22, 32), pixel(&contact, 22, 32));
    Ok(())
}

#[test]
fn excessive_overdraw_stops_before_the_next_face() -> Result<(), String> {
    let mut frame = super::Frame::new(8);
    let face = [Vec3::ZERO, Vec3::X * 8., Vec3::Y * 8.];
    let mut budget = 64;
    frame.rasterize(0, face, &mut budget)?;
    assert!(frame.rasterize(1, face, &mut budget).is_err());
    Ok(())
}

#[test]
fn rejects_invalid_frame_and_mesh_inputs() {
    let mut mesh = layers();
    for side in [0, MAX_SIDE + 1, u32::MAX] {
        assert!(render(&mesh, side, 0.).is_err());
    }
    for yaw in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(render(&mesh, 64, yaw).is_err());
    }
    assert!(render(&Mesh::default(), 64, 0.).is_err());
    mesh.triangles[0][0] = u32::MAX;
    assert!(render(&mesh, 64, 0.).is_err());
    mesh.triangles[0][0] = 0;
    mesh.vertices[0].position.x = f32::NAN;
    assert!(render(&mesh, 64, 0.).is_err());
}
