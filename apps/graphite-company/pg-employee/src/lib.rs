use glam::Vec3;

mod cli;
#[cfg(test)]
pub mod company;
#[cfg(test)]
extern crate self as pg_employee;
pub mod directory;
mod glb;
pub mod memory;
#[cfg(test)]
#[path = "../examples/employee_v2/import.rs"]
mod offline;
mod render;
pub mod roster;
mod shape;

#[cfg(test)]
fn sample_recipe() -> &'static str {
    include_str!("../../../../docs/16-EMPLOYEES.md")
        .split_once("```json")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0
        .trim()
}

pub use cli::avatar_cli;

#[derive(Debug, Copy, Clone)]
pub(crate) struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub color: [u8; 3],
    pub gloss: f32,
}

#[derive(Debug, Default)]
pub(crate) struct Mesh {
    pub vertices: Vec<Vertex>,
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Debug)]
pub struct Model {
    metadata: glb::Metadata,
    mesh: Mesh,
}

impl Model {
    pub fn from_glb(bytes: &[u8], expected_id: &str) -> Result<Self, String> {
        glb::decode(bytes, expected_id)
    }

    pub fn title(&self) -> &str {
        &self.metadata.title
    }

    pub fn intent(&self) -> &str {
        &self.metadata.intent
    }

    /// Yaw is in radians. Pixels are straight-alpha RGBA8.
    pub fn render(&self, side: u32, yaw: f32) -> Result<Vec<u8>, String> {
        render::render(&self.mesh, side, yaw)
    }
}
