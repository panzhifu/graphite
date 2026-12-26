use std::ffi::OsString;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use tempfile::NamedTempFile;

use crate::directory::EmployeeDirectory;
use crate::{Model, glb, shape};
use graphite_company_model::EmployeeId;

#[cfg(test)]
mod tests;

const USAGE: &str = "用法：preview <配方.json> <临时.png> [角度] | create <配方.json> <配置目录> | replace <配方.json> <配置目录> | render <工号.glb> <临时.png> [角度]";
const SIDE: u32 = 768;

/// Receives the subcommand and arguments after --employee-avatar.
pub fn avatar_cli(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let args: Vec<_> = args.into_iter().take(5).collect();
    let [command, source, dest, rest @ ..] = &args[..] else {
        return Err(USAGE.into());
    };
    let source = Path::new(source);
    let dest = Path::new(dest);
    let command = command.to_str().ok_or(USAGE)?;
    if rest.len() > 1
        || !matches!(command, "preview" | "create" | "replace" | "render")
        || (matches!(command, "create" | "replace") && !rest.is_empty())
    {
        return Err(USAGE.into());
    }
    local_path(source)?;
    local_path(dest)?;
    if matches!(command, "create" | "replace") {
        let (model, bytes) = compile_recipe(source)?;
        let id = &model.metadata.employee_id;
        let employee_id = EmployeeId::parse(id).map_err(|error| error.to_string())?;
        let directory = EmployeeDirectory::open_at(dest).map_err(|error| error.to_string())?;
        let binding = directory
            .employee_binding(&employee_id)
            .map_err(|error| error.to_string())?;
        let existing = directory
            .snapshot()
            .map_err(|error| error.to_string())?
            .employee(&employee_id)
            .and_then(|employee| employee.avatar.as_ref())
            .is_some();
        if command == "create" && existing {
            return Err("目标已存在，不能覆盖已有形象或预览".into());
        }
        directory
            .set_employee_avatar(&employee_id, binding.version, &bytes)
            .map_err(|error| error.to_string())?;
        if command == "replace" && existing {
            println!("已更新 {id} 的形象《{}》", model.title());
        } else {
            println!("已固定 {id} 的形象《{}》", model.title());
        }
        return Ok(());
    }
    if !extension(dest, "png") {
        return Err("预览输出须指定新的 .png 文件".into());
    }
    let yaw = match rest.first() {
        None => 0.0,
        Some(arg) => {
            arg.to_str()
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .ok_or("角度应为有限数字（度）")?
                % 360.0
        }
    };
    let model = if command == "preview" {
        compile_recipe(source)?.0
    } else {
        if !extension(source, "glb") {
            return Err("请提供以工号命名的 .glb 文件".into());
        }
        let id = source
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("GLB 文件名应为工号")?;
        Model::from_glb(&read_limited(source, glb::MAX_BYTES)?, id)?
    };
    let rgba = model.render(SIDE, yaw.to_radians())?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, SIDE, SIDE, ExtendedColorType::Rgba8)
        .map_err(|e| format!("PNG 编码失败，{e}"))?;
    save_new(dest, &png)?;
    println!("已输出《{}》的 {yaw}° 预览", model.title());
    Ok(())
}

fn compile_recipe(path: &Path) -> Result<(Model, Vec<u8>), String> {
    let model = shape::build(&read_limited(path, 1024 * 1024)?)?;
    let bytes = glb::encode(&model)?;
    let checked = Model::from_glb(&bytes, &model.metadata.employee_id)?;
    Ok((checked, bytes))
}

fn extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
}

fn local_path(path: &Path) -> Result<(), String> {
    let text = path.as_os_str().to_string_lossy();
    if text.is_empty()
        || text.starts_with(['/', '\\']) && text[1..].starts_with(['/', '\\'])
        || text.contains("://")
    {
        return Err("请指定本地文件或目录".into());
    }
    #[cfg(windows)]
    if path.components().any(|part| matches!(part, std::path::Component::Normal(name) if name.to_string_lossy().contains(':'))) {
        return Err("不支持文件数据流路径".into());
    }
    Ok(())
}

fn read_limited(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let meta = path
        .symlink_metadata()
        .map_err(|e| format!("无法读取输入文件，{e}"))?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(format!("输入须为普通文件，最多 {limit} 字节"));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("读取输入失败，{e}"))?;
    if bytes.len() > limit {
        return Err(format!("输入超过 {limit} 字节"));
    }
    Ok(bytes)
}

fn save_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp =
        NamedTempFile::new_in(dir).map_err(|e| format!("无法在输出目录暂存文件，{e}"))?;
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|e| format!("写入失败，{e}"))?;
    temp.persist_noclobber(path).map_err(|e| {
        if e.error.kind() == ErrorKind::AlreadyExists {
            "目标已存在，不能覆盖已有形象或预览".to_owned()
        } else {
            format!("无法保存新文件，{}", e.error)
        }
    })?;
    Ok(())
}
