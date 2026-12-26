//! 读取 Graphite Home 的在任员工快照。只有名册决定任职，形象和评审均可缺省。
pub(crate) mod reviews;
pub(crate) mod team;
#[cfg(test)]
mod tests;

use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::Model;
use team::Team;

const TEAM_FILE: &str = "organization/team.toml";
const MAX_MODEL_BYTES: u64 = crate::glb::MAX_BYTES as u64;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Employee {
    pub id: String,
    pub name: String,
    pub department: String,
    pub title: String,
    pub status: String,
    pub reports_to: String,
    pub start_date: String,
    pub skills: Vec<String>,
    pub reviews: usize,
    #[serde(skip)]
    pub model: Option<Arc<Model>>,
    pub model_error: Option<String>,
}

/// 显式指定的 Home 无效时直接报告，避免误用另一份名册。
pub fn resolve_home() -> Result<PathBuf, String> {
    resolve_with(|_| false)
}

pub(crate) fn resolve_with(existing: impl Fn(&Path) -> bool) -> Result<PathBuf, String> {
    let explicit = env::var_os("GRAPHITE_HOME").map(PathBuf::from);
    let cwd = env::current_dir().ok();
    let program = env::current_exe().ok();
    discover(
        explicit,
        [cwd.as_deref(), program.as_deref().and_then(Path::parent)]
            .into_iter()
            .flatten(),
        existing,
    )
}

fn discover<'a>(
    explicit: Option<PathBuf>,
    roots: impl IntoIterator<Item = &'a Path>,
    existing: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let found = |home: &Path| existing(home) || home.join(TEAM_FILE).is_file();
    if let Some(home) = explicit {
        if local_root(&home) && found(&home) {
            return Ok(home);
        }
        return Err(format!(
            "请检查 GRAPHITE_HOME，未找到名册 {}",
            home.join(TEAM_FILE).display()
        ));
    }
    for root in roots.into_iter().filter(|path| local_root(path)) {
        for dir in root.ancestors().take_while(|p| p.is_absolute()) {
            if found(dir) {
                return Ok(dir.to_owned());
            }
            let home = dir.join("Graphite-Home");
            if found(&home) {
                return Ok(home);
            }
        }
    }
    Err(format!(
        "找不到员工名册，请将 GRAPHITE_HOME 设为包含 {TEAM_FILE} 的目录"
    ))
}

pub(crate) fn local_root(path: &Path) -> bool {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        return matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_));
    }
    let text = path.as_os_str().to_string_lossy();
    !text.is_empty() && !text.starts_with("//") && !text.starts_with(r"\\") && !text.contains("://")
}

/// 仅检查工号和在任记录。创建形象无需加载任何已有模型或评审。
pub fn ensure_employee(home: &Path, id: &str) -> Result<(), String> {
    if !team::valid_id(id) {
        return Err("工号须为 GH- 加四位数字".into());
    }
    if Team::read(home)?
        .people
        .get(id)
        .is_some_and(|p| p.current().next().is_some())
    {
        Ok(())
    } else {
        Err(format!("名册中没有在任员工 {id}，请核对工号和任命"))
    }
}

pub fn load() -> Result<Vec<Employee>, String> {
    load_from(&resolve_home()?)
}

/// 每个在任工号对应一名员工。形象加载失败只影响本人的 model_error。
pub fn load_from(home: &Path) -> Result<Vec<Employee>, String> {
    let mut team = Team::read(home)?;
    let org = home.join("organization");
    reviews::count(&org.join("reviews"), &mut team)?;
    let mut employees = Vec::new();
    for (id, person) in team.people {
        let mut positions = person.current().peekable();
        let Some(first) = positions.peek() else {
            continue;
        };
        let reports_to = first.reports_to.clone();
        let (model, model_error) = match avatar(&org, &id) {
            Ok(model) => (Some(Arc::new(model)), None),
            Err(error) => (None, Some(error)),
        };
        let mut departments = Vec::new();
        let mut titles = Vec::new();
        let mut statuses = Vec::new();
        let mut starts = Vec::new();
        for position in positions {
            let role = &team.roles[&position.role];
            departments.push(role.department.as_str());
            titles.push(role.title.as_str());
            statuses.push(position.status.label());
            starts.push(position.start_date.to_string());
        }
        employees.push(Employee {
            id,
            name: person.name,
            department: departments.join("、"),
            title: titles.join("、"),
            status: statuses.join("、"),
            reports_to,
            start_date: starts.join("、"),
            skills: person.skills.iter().map(|s| skill_label(s)).collect(),
            reviews: person.reviews,
            model,
            model_error,
        });
    }
    Ok(employees)
}

pub(crate) fn skill_label(skill: &str) -> String {
    match skill {
        "principle-fix-root-causes" => "根因分析与修复",
        "reflect" => "复盘与改进",
        "technical-writing" => "技术写作",
        "gpui-development" => "GPUI 桌面开发",
        "rust-best-practices" => "Rust 工程实践",
        "principle-test-behavior-not-implementation" => "行为测试",
        "benchmark-checklist" => "性能基准测试",
        _ => return skill.replace('-', " "),
    }
    .to_owned()
}

pub(crate) fn avatar(org: &Path, id: &str) -> Result<Model, String> {
    let dir = org.join("avatars");
    let path = dir.join(format!("{id}.glb"));
    let bytes = check_dir(&dir)
        .and_then(|()| read_file(&path, MAX_MODEL_BYTES))
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                format!("未找到形象文件 organization/avatars/{id}.glb")
            } else {
                format!("无法读取形象 {id}.glb，{e}")
            }
        })?;
    Model::from_glb(&bytes, id).map_err(|e| format!("形象文件 {id}.glb 无效，{e}"))
}

pub(crate) fn local_metadata(path: &Path) -> io::Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("不能使用链接或目录联接"));
        }
    }
    Ok(meta)
}

pub(crate) fn check_dir(path: &Path) -> io::Result<()> {
    if !local_metadata(path)?.is_dir() {
        return Err(io::Error::other("须为本地目录，不能使用链接"));
    }
    Ok(())
}

pub(crate) fn read_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let meta = local_metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::other("须为普通文件，不能使用链接"));
    }
    let too_large = || io::Error::other(format!("文件超过 {limit} 字节上限"));
    if meta.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}
