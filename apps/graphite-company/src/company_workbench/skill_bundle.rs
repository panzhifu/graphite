//! Skill package validation, resource asset storage, install and uninstall
//! operations backed by the standalone company skills canvas.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use graphite_company_model::{
    SkillPackageManifest, SkillResource, parse_skill_md, valid_resource_path,
};
use pg_employee::directory::compat::DirectoryCompany;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::skill_store;
use super::workspace_store::{CompanyDocument, CompanyWorkspace, SkillDraft};

const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 16 * 1024 * 1024;
const MAX_FILES: usize = 256;
const MAX_READ_BYTES: usize = 512 * 1024;
const IGNORED_RESOURCE_DIRS: [&str; 2] = ["target", "node_modules"];

#[derive(Debug, Clone)]
pub struct PackageFile {
    pub path: String,
    pub mime: String,
    pub bytes: Vec<u8>,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct SkillPackage {
    pub manifest: SkillPackageManifest,
    pub files: Vec<PackageFile>,
    pub checksum: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallOutcome {
    pub skill_id: String,
    pub skill_document_id: String,
    pub title: String,
    pub version: String,
    pub checksum: String,
    pub resource_count: usize,
    pub updated: bool,
    pub up_to_date: bool,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn mime_for(path: &str) -> &'static str {
    let extension = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "md" => "text/markdown",
        "txt" | "log" => "text/plain",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "rs" => "text/x-rust",
        "py" => "text/x-python",
        "sh" => "text/x-shellscript",
        "ps1" => "text/x-powershell",
        "js" | "mjs" | "cjs" => "text/javascript",
        "ts" => "text/x-typescript",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "xml" => "application/xml",
        "csv" => "text/csv",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

fn load_resource_file(
    root: &Path,
    relative: &str,
    files: &mut Vec<PackageFile>,
    total: &mut usize,
) -> Result<(), String> {
    if !valid_resource_path(relative) {
        return Err(format!("技能资源路径不合法：{relative}"));
    }
    if files.len() >= MAX_FILES {
        return Err(format!("技能资源文件超过上限 {MAX_FILES} 个"));
    }
    let path = root.join(relative);
    let canonical = fs::canonicalize(&path)
        .map_err(|error| format!("解析技能资源 {} 失败：{error}", path.display()))?;
    if !canonical.starts_with(root) {
        return Err(format!("技能资源路径越界：{relative}"));
    }
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| format!("读取技能资源 {} 失败：{error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!("技能资源必须是普通文件：{relative}"));
    }
    let size = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
    if size > MAX_FILE_BYTES {
        return Err(format!("技能资源文件过大（{size} 字节）：{relative}"));
    }
    *total += size;
    if *total > MAX_TOTAL_BYTES {
        return Err("技能资源包总大小超过 16 MiB".into());
    }
    let bytes = fs::read(&path)
        .map_err(|error| format!("读取技能资源 {} 失败：{error}", path.display()))?;
    let sha256 = sha256_hex(&bytes);
    files.push(PackageFile {
        path: relative.to_owned(),
        mime: mime_for(relative).to_owned(),
        bytes,
        sha256,
    });
    Ok(())
}

fn walk_resources(
    root: &Path,
    relative_dir: &str,
    files: &mut Vec<PackageFile>,
    total: &mut usize,
) -> Result<(), String> {
    let dir = root.join(relative_dir);
    if !dir.exists() {
        return Ok(());
    }
    let canonical = fs::canonicalize(&dir)
        .map_err(|error| format!("解析技能资源目录 {} 失败：{error}", dir.display()))?;
    if !canonical.starts_with(root) {
        return Err(format!("技能资源目录越界：{relative_dir}"));
    }
    let mut entries = fs::read_dir(&dir)
        .map_err(|error| format!("读取技能资源目录 {} 失败：{error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("读取技能资源目录条失败：{error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = format!("{relative_dir}/{name}");
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| format!("读取技能资源 {} 失败：{error}", relative))?;
        if metadata.file_type().is_symlink() {
            return Err(format!("技能资源不能是符号链接：{relative}"));
        }
        if metadata.is_dir() {
            if name.starts_with('.') {
                continue;
            }
            walk_resources(root, &relative, files, total)?;
        } else if metadata.is_file() {
            load_resource_file(root, &relative, files, total)?;
        }
    }
    Ok(())
}

fn resource_roots(root: &Path) -> Result<Vec<String>, String> {
    let mut roots = Vec::new();
    let entries = fs::read_dir(root)
        .map_err(|error| format!("读取技能目录 {} 失败：{error}", root.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("读取技能目录条目失败：{error}"))?;
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || IGNORED_RESOURCE_DIRS.contains(&name.as_str()) {
            continue;
        }
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| format!("读取技能资源目录 {name} 失败：{error}"))?;
        if metadata.file_type().is_symlink() {
            return Err(format!("技能资源不能是符号链接：{name}"));
        }
        if metadata.is_dir() {
            roots.push(name);
        }
    }
    roots.sort();
    Ok(roots)
}

/// Read and validate a local skill package directory.
pub fn load_package(root: &Path) -> Result<SkillPackage, String> {
    if !root.is_dir() {
        return Err(format!("技能目录不存在：{}", root.display()));
    }
    let canonical_root = fs::canonicalize(root)
        .map_err(|error| format!("解析技能目录 {} 失败：{error}", root.display()))?;
    let root = canonical_root.as_path();
    let skill_path = root.join("SKILL.md");
    let metadata = fs::symlink_metadata(&skill_path)
        .map_err(|error| format!("读取 {} 失败：{error}", skill_path.display()))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("技能包缺少普通文件 SKILL.md".into());
    }
    if metadata.len() as usize > MAX_FILE_BYTES {
        return Err("SKILL.md 超过 2 MiB 上限".into());
    }
    let text = fs::read_to_string(&skill_path)
        .map_err(|error| format!("读取 {} 失败：{error}", skill_path.display()))?;
    let manifest =
        parse_skill_md(&text).map_err(|error| format!("{}: {error}", skill_path.display()))?;
    let mut files = Vec::new();
    let mut total = 0usize;
    for root_name in resource_roots(root)? {
        walk_resources(root, &root_name, &mut files, &mut total)?;
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let mut hasher = Sha256::new();
    hasher.update(b"SKILL.md\0");
    hasher.update(sha256_hex(text.as_bytes()).as_bytes());
    hasher.update(b"\n");
    for file in &files {
        hasher.update(file.path.as_bytes());
        hasher.update(b"\0");
        hasher.update(file.sha256.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let checksum: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(SkillPackage {
        manifest,
        files,
        checksum,
    })
}

fn outcome_of(
    document: &CompanyDocument,
    updated: bool,
    up_to_date: bool,
    resource_count: usize,
) -> InstallOutcome {
    let skill = document.skill.as_ref();
    InstallOutcome {
        skill_id: skill
            .map(|value| value.skill_id.clone())
            .unwrap_or_default(),
        skill_document_id: document.document_id.to_string(),
        title: document.title.clone(),
        version: skill.map(|value| value.version.clone()).unwrap_or_default(),
        checksum: skill
            .map(|value| value.checksum.clone())
            .unwrap_or_default(),
        resource_count,
        updated,
        up_to_date,
    }
}

/// Install or update a validated package directory into the skills canvas.
pub fn install_package(
    config_root: &Path,
    skill_id: &str,
    source_kind: &str,
    source_uri: &str,
    source_ref: &str,
    package_dir: &Path,
) -> Result<InstallOutcome, String> {
    let package = load_package(package_dir)?;
    if package.manifest.name != skill_id {
        return Err(format!(
            "技能包名称 {} 与请求的技能 {} 不一致",
            package.manifest.name, skill_id
        ));
    }
    let workspace = CompanyWorkspace::new(config_root);
    let existing =
        skill_store::read_skill(config_root, skill_id).map_err(|error| error.to_string())?;
    if let Some(document) = &existing
        && let Some(skill) = &document.skill
        && !skill.locally_modified
        && !skill.checksum.is_empty()
        && skill.checksum == package.checksum
    {
        return Ok(outcome_of(document, false, true, skill.resource_count));
    }
    let mut skills = workspace.open_skills().map_err(|error| error.to_string())?;
    let mut resources = Vec::with_capacity(package.files.len());
    for file in &package.files {
        let asset = skills.put_asset(&file.mime, &file.bytes);
        resources.push(SkillResource {
            path: file.path.clone(),
            mime: file.mime.clone(),
            size: file.bytes.len() as u64,
            sha256: file.sha256.clone(),
            asset_hash: asset.hash,
        });
    }
    let timestamp = now();
    let enabled = existing
        .as_ref()
        .and_then(|document| document.skill.as_ref())
        .map(|skill| skill.enabled)
        .unwrap_or(true);
    let global = existing
        .as_ref()
        .and_then(|document| document.skill.as_ref())
        .map(|skill| skill.global)
        .unwrap_or(false);
    let always_load = existing
        .as_ref()
        .and_then(|document| document.skill.as_ref())
        .map(|skill| skill.always_load)
        .unwrap_or(false);
    let installed_at = existing
        .as_ref()
        .and_then(|document| document.skill.as_ref())
        .map(|skill| skill.installed_at)
        .filter(|value| *value > 0)
        .unwrap_or(timestamp);
    let resource_count = resources.len();
    let body = if package.manifest.body.trim().is_empty() {
        format!(
            "# {}\n\n{}",
            package.manifest.title, package.manifest.description
        )
    } else {
        package.manifest.body.clone()
    };
    let draft = SkillDraft {
        skill_id: skill_id.to_owned(),
        title: package.manifest.title.clone(),
        description: package.manifest.description.clone(),
        version: package.manifest.version.clone(),
        markdown: body,
        enabled,
        source_kind: source_kind.to_owned(),
        source_uri: source_uri.to_owned(),
        source_ref: source_ref.to_owned(),
        checksum: package.checksum.clone(),
        locally_modified: false,
        global,
        always_load,
        resources,
        installed_at,
        updated_at: timestamp,
    };
    let (document, updated) = match existing {
        Some(current) => {
            let document = skills
                .replace_skill(current.document_id, draft)
                .map_err(|error| error.to_string())?;
            (document, true)
        }
        None => {
            let document = skills
                .create_skill(draft)
                .map_err(|error| error.to_string())?;
            skill_store::bind_document(config_root, skill_id, document.document_id)
                .map_err(|error| error.to_string())?;
            (document, false)
        }
    };
    Ok(outcome_of(&document, updated, false, resource_count))
}

pub fn set_skill_enabled(
    config_root: &Path,
    skill_id: &str,
    enabled: bool,
) -> Result<CompanyDocument, String> {
    let document = skill_store::read_skill(config_root, skill_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("技能不存在：{skill_id}"))?;
    let workspace = CompanyWorkspace::new(config_root);
    let mut skills = workspace.open_skills().map_err(|error| error.to_string())?;
    skills
        .set_skill_enabled(document.document_id, enabled)
        .map_err(|error| error.to_string())
}

pub fn set_skill_global(
    config_root: &Path,
    skill_id: &str,
    global: bool,
) -> Result<CompanyDocument, String> {
    let document = skill_store::read_skill(config_root, skill_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("技能不存在：{skill_id}"))?;
    let workspace = CompanyWorkspace::new(config_root);
    let mut skills = workspace.open_skills().map_err(|error| error.to_string())?;
    skills
        .set_skill_global(document.document_id, global)
        .map_err(|error| error.to_string())
}

pub fn set_skill_always_load(
    config_root: &Path,
    skill_id: &str,
    always_load: bool,
) -> Result<CompanyDocument, String> {
    let document = skill_store::read_skill(config_root, skill_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("技能不存在：{skill_id}"))?;
    let workspace = CompanyWorkspace::new(config_root);
    let mut skills = workspace.open_skills().map_err(|error| error.to_string())?;
    skills
        .set_skill_always_load(document.document_id, always_load)
        .map_err(|error| error.to_string())
}

pub fn uninstall_skill(config_root: &Path, skill_id: &str) -> Result<CompanyDocument, String> {
    let document = skill_store::read_skill(config_root, skill_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("技能不存在：{skill_id}"))?;
    let company = DirectoryCompany::open_at(config_root)?;
    let profiles = company.profiles()?;
    let assigned: Vec<String> = profiles
        .into_iter()
        .filter(|profile| profile.skills.iter().any(|skill| skill == skill_id))
        .map(|profile| profile.employee_id)
        .collect();
    if !assigned.is_empty() {
        return Err(format!(
            "技能 {skill_id} 已分配给员工 {}，请先解除分配后再卸载",
            assigned.join(", ")
        ));
    }
    let workspace = CompanyWorkspace::new(config_root);
    let mut skills = workspace.open_skills().map_err(|error| error.to_string())?;
    skills
        .delete(document.document_id)
        .map_err(|error| error.to_string())?;
    skill_store::remove_mapping(config_root, skill_id).map_err(|error| error.to_string())?;
    Ok(document)
}

fn is_text_resource(resource: &SkillResource) -> bool {
    resource.mime.starts_with("text/")
        || matches!(
            resource.mime.as_str(),
            "application/json" | "application/yaml" | "application/toml" | "application/xml"
        )
}

pub fn read_skill_resource(
    config_root: &Path,
    employee_id: &str,
    skill_id: &str,
    path: &str,
) -> Result<Value, String> {
    let company = DirectoryCompany::open_at(config_root)?;
    let profile = company.profile(employee_id, false)?;
    let document = skill_store::read_skill(config_root, skill_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("技能不存在：{skill_id}"))?;
    let skill = document
        .skill
        .as_ref()
        .ok_or_else(|| format!("技能 {skill_id} 没有资源资产"))?;
    if !profile.skills.iter().any(|skill| skill == skill_id) && !skill.global {
        return Err(format!(
            "技能 {skill_id} 未分配给员工 {employee_id} 且不是全局技能"
        ));
    }
    if !skill.enabled {
        return Err(format!("技能 {skill_id} 已停用"));
    }
    let resource = skill
        .resources
        .iter()
        .find(|resource| resource.path == path)
        .ok_or_else(|| format!("技能 {skill_id} 不包含资源 {path}"))?;
    if resource.size as usize > MAX_READ_BYTES {
        return Err(format!(
            "资源 {path} 过大（{} 字节），超过工具读取上限 {}",
            resource.size, MAX_READ_BYTES
        ));
    }
    let workspace = CompanyWorkspace::new(config_root);
    let skills = workspace.open_skills().map_err(|error| error.to_string())?;
    let bytes = skills
        .engine
        .document()
        .assets()
        .get_by_hash(&resource.asset_hash)
        .ok_or_else(|| format!("资源 {path} 的资产字节缺失"))?;
    let mut value = json!({
        "skill_id": skill_id,
        "path": path,
        "mime": resource.mime,
        "size": resource.size,
        "sha256": resource.sha256,
        "asset_hash": resource.asset_hash,
    });
    if is_text_resource(resource)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        value["encoding"] = json!("utf8");
        value["content"] = json!(text);
    } else {
        value["encoding"] = json!("base64");
        value["content"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_package(root: &Path, name: &str) {
        fs::create_dir_all(root.join("references")).unwrap();
        fs::create_dir_all(root.join("scripts")).unwrap();
        fs::create_dir_all(root.join("examples")).unwrap();
        fs::write(
            root.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: 测试技能\nversion: 1.0.0\n---\n\n# 测试技能\n\n正文"),
        )
        .unwrap();
        fs::write(root.join("references/guide.md"), "参考内容").unwrap();
        fs::write(root.join("scripts/run.sh"), "#!/bin/sh\necho hi\n").unwrap();
        fs::write(root.join("examples/sample.md"), "示例内容").unwrap();
    }

    #[test]
    fn loads_package_resources_and_rejects_bad_paths() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir.path().join("skill");
        write_package(&pkg, "demo-skill");
        let package = load_package(&pkg).unwrap();
        assert_eq!(package.manifest.name, "demo-skill");
        assert_eq!(package.files.len(), 3);
        assert!(
            package
                .files
                .iter()
                .any(|file| file.path == "references/guide.md")
        );
        assert!(
            package
                .files
                .iter()
                .any(|file| file.path == "scripts/run.sh")
        );
        assert!(
            package
                .files
                .iter()
                .any(|file| file.path == "examples/sample.md")
        );
        assert!(!package.checksum.is_empty());
        assert!(!valid_resource_path("../escape.md"));
        assert!(!valid_resource_path(".hidden/file"));
        assert!(valid_resource_path("examples/sample.md"));
    }

    #[test]
    fn install_persists_skill_and_resource_assets() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir.path().join("skill");
        write_package(&pkg, "demo-skill");
        let config = dir.path().join("config");
        let outcome =
            install_package(&config, "demo-skill", "local", "local-src", ".", &pkg).unwrap();
        assert_eq!(outcome.resource_count, 3);
        assert!(!outcome.up_to_date);
        let document = skill_store::read_skill(&config, "demo-skill")
            .unwrap()
            .unwrap();
        let skill = document.skill.as_ref().unwrap();
        assert_eq!(skill.resources.len(), 3);
        assert_eq!(skill.version, "1.0.0");
        // Idempotent reinstall reports up-to-date without a new version.
        let again =
            install_package(&config, "demo-skill", "local", "local-src", ".", &pkg).unwrap();
        assert!(again.up_to_date);
        let _directory = pg_employee::directory::EmployeeDirectory::open_at(&config).unwrap();
        let company = DirectoryCompany::open_at(&config).unwrap();
        let employee_id = company
            .add_trial(&pg_employee::directory::compat::StaffEdit {
                name: "测试员工".into(),
                direction: "测试".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: vec!["demo-skill".into()],
            })
            .unwrap();
        let text = read_skill_resource(&config, &employee_id, "demo-skill", "references/guide.md")
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(text["content"], "参考内容");
        let example =
            read_skill_resource(&config, &employee_id, "demo-skill", "examples/sample.md")
                .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(example["content"], "示例内容");
    }

    #[test]
    fn global_flags_survive_update_and_allow_resource_reads() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir.path().join("skill");
        write_package(&pkg, "global-skill");
        let config = dir.path().join("config");
        install_package(&config, "global-skill", "local", "local-src", ".", &pkg).unwrap();
        set_skill_global(&config, "global-skill", true).unwrap();
        set_skill_always_load(&config, "global-skill", true).unwrap();
        // Force a source update and verify flags are preserved.
        let skill_md = pkg.join("SKILL.md");
        let mut text = fs::read_to_string(&skill_md).unwrap();
        text.push_str("\n\n新增说明");
        fs::write(&skill_md, text).unwrap();
        let outcome =
            install_package(&config, "global-skill", "local", "local-src", ".", &pkg).unwrap();
        assert!(outcome.updated);
        let document = skill_store::read_skill(&config, "global-skill")
            .unwrap()
            .unwrap();
        let skill = document.skill.as_ref().unwrap();
        assert!(skill.global);
        assert!(skill.always_load);
        let _directory = pg_employee::directory::EmployeeDirectory::open_at(&config).unwrap();
        let company = DirectoryCompany::open_at(&config).unwrap();
        let employee_id = company
            .add_trial(&pg_employee::directory::compat::StaffEdit {
                name: "未分配员工".into(),
                direction: "测试".into(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
        let text =
            read_skill_resource(&config, &employee_id, "global-skill", "references/guide.md")
                .unwrap();
        assert_eq!(text["content"], "参考内容");
    }
}
