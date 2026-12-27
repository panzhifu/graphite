use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Model;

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
        if self.schema_version != 2 {
            return Err("仅支持形象格式 schema_version 2".into());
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

pub(super) fn encode(model: &Model) -> Result<Vec<u8>, String> {
    let mut scene = model.scene.clone();
    scene.extras = serde_json::to_value(&model.metadata).map_err(|error| error.to_string())?;
    let bytes = scene.to_glb()?;
    if bytes.len() > MAX_BYTES {
        return Err("GLB 超过 16 MiB 限制".into());
    }
    Ok(bytes)
}

pub(super) fn decode(bytes: &[u8], expected_id: &str) -> Result<Model, String> {
    if bytes.len() > MAX_BYTES {
        return Err("GLB 超过 16 MiB 限制".into());
    }
    let scene = pg_modeler::Scene::from_glb(bytes)?;
    let metadata_value: Value = scene.extras.clone();
    let metadata: Metadata = serde_json::from_value(metadata_value)
        .map_err(|_| "GLB 缺少或包含无效形象信息".to_string())?;
    metadata.validate()?;
    if expected_id != metadata.employee_id {
        return Err("GLB 内的工号与文件工号不一致".into());
    }
    Ok(Model { metadata, scene })
}

#[cfg(test)]
mod tests;
