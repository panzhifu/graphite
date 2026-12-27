mod cli;
#[cfg(test)]
extern crate self as pg_employee;
pub mod directory;
mod glb;
pub mod memory;
pub mod memory_audit;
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

#[derive(Debug)]
pub struct Model {
    pub(crate) metadata: glb::Metadata,
    pub(crate) scene: pg_modeler::Scene,
}

pub struct CompiledAvatar {
    pub model: Model,
    pub glb: Vec<u8>,
}

pub fn compile_recipe(bytes: &[u8]) -> Result<CompiledAvatar, String> {
    let model = shape::build(bytes)?;
    let glb = glb::encode(&model)?;
    let checked = Model::from_glb(&glb, model.metadata.employee_id.as_str())?;
    Ok(CompiledAvatar {
        model: checked,
        glb,
    })
}

impl Model {
    pub fn from_glb(bytes: &[u8], expected_id: &str) -> Result<Self, String> {
        glb::decode(bytes, expected_id)
    }

    pub fn employee_id(&self) -> &str {
        &self.metadata.employee_id
    }

    pub fn title(&self) -> &str {
        &self.metadata.title
    }

    pub fn intent(&self) -> &str {
        &self.metadata.intent
    }

    pub fn scene(&self) -> &pg_modeler::Scene {
        &self.scene
    }

    /// Yaw is in radians. Pixels are straight-alpha RGBA8.
    pub fn render(&self, side: u32, yaw: f32) -> Result<Vec<u8>, String> {
        self.scene.render(side, yaw)
    }
}
