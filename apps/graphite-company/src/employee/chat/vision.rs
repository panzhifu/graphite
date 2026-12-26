//! Renders the current employee's fixed avatar to a PNG attachment so a
//! vision-capable model can inspect its own appearance.

use std::path::Path;

use base64::Engine as _;
use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};
use pg_agent_core::ModelImage;
use pg_employee::directory::EmployeeDirectory;

const AVATAR_SIDE: u32 = 512;

pub(super) fn own_avatar_images(config_root: &Path, employee_id: &str) -> Vec<ModelImage> {
    match render_own_avatar(config_root, employee_id) {
        Ok(image) => vec![image],
        Err(error) => {
            log::warn!(target: "agent.vision", "cannot render own avatar for {employee_id}: {error}");
            Vec::new()
        }
    }
}

fn render_own_avatar(config_root: &Path, employee_id: &str) -> Result<ModelImage, String> {
    let id = graphite_company_model::EmployeeId::parse(employee_id)
        .map_err(|error| error.to_string())?;
    let directory = EmployeeDirectory::open_at(config_root).map_err(|error| error.to_string())?;
    let bytes = directory
        .avatar_bytes(&id)
        .map_err(|error| error.to_string())?;
    let model = pg_employee::Model::from_glb(&bytes, employee_id)?;
    let rgba = model.render(AVATAR_SIDE, 0.0)?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, AVATAR_SIDE, AVATAR_SIDE, ExtendedColorType::Rgba8)
        .map_err(|error| format!("PNG encode failed: {error}"))?;
    let data = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(ModelImage::new("image/png", data))
}
