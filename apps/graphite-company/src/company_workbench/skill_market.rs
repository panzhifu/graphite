//! Skill market sources, cache synchronization and candidate search.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use graphite_company_model::{SkillPackageManifest, parse_skill_md, valid_skill_id};
use serde::{Deserialize, Serialize};

use super::skill_bundle::{InstallOutcome, install_package};
use super::skill_store;

const SOURCES_FILE: &str = "skill_sources.json";
const MARKET_DIR: &str = "skill-market";
const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SkillSource {
    Local {
        id: String,
        path: String,
    },
    GitHub {
        id: String,
        repo: String,
        #[serde(default)]
        branch: String,
        #[serde(default)]
        path: String,
    },
    Registry {
        id: String,
        url: String,
    },
}

impl SkillSource {
    pub fn id(&self) -> &str {
        match self {
            Self::Local { id, .. } | Self::GitHub { id, .. } | Self::Registry { id, .. } => id,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Local { .. } => "local",
            Self::GitHub { .. } => "github",
            Self::Registry { .. } => "registry",
        }
    }

    /// Normalized source identity used for provenance and update matching.
    pub fn identity(&self) -> String {
        match self {
            Self::Local { path, .. } => {
                let path = Path::new(path.trim());
                fs::canonicalize(path)
                    .unwrap_or_else(|_| path.to_path_buf())
                    .to_string_lossy()
                    .into_owned()
            }
            Self::GitHub {
                repo, branch, path, ..
            } => {
                let repo = repo.trim().trim_end_matches('/').trim_end_matches(".git");
                let branch = branch.trim();
                let prefix = path.trim().trim_matches('/');
                let mut out = format!("github:{repo}");
                if !branch.is_empty() {
                    out.push('@');
                    out.push_str(branch);
                }
                if !prefix.is_empty() {
                    out.push(':');
                    out.push_str(prefix);
                }
                out
            }
            Self::Registry { url, .. } => {
                format!("registry:{}", url.trim().trim_end_matches('/'))
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SourcesFile {
    #[serde(default = "default_schema")]
    schema_version: u32,
    #[serde(default)]
    sources: Vec<SkillSource>,
}

fn default_schema() -> u32 {
    SCHEMA_VERSION
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceSyncReport {
    pub source_id: String,
    pub kind: String,
    pub skill_count: usize,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MarketSkill {
    pub source_id: String,
    pub source_kind: String,
    pub skill_id: String,
    pub title: String,
    pub description: String,
    pub version: String,
    pub path: String,
    pub checksum: String,
    pub installed: bool,
    pub document_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MarketSearchResult {
    pub skills: Vec<MarketSkill>,
    pub pending_sources: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RegistryIndex {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    skills: Vec<RegistryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RegistryEntry {
    #[serde(default)]
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    repository: String,
    #[serde(default)]
    branch: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    checksum: String,
}

#[derive(Debug, Clone)]
struct FoundSkill {
    manifest: SkillPackageManifest,
    path: String,
}

pub fn sources_path(config_root: &Path) -> PathBuf {
    config_root.join("agent-company").join(SOURCES_FILE)
}

pub(super) fn market_dir(config_root: &Path) -> PathBuf {
    config_root.join("agent-company").join(MARKET_DIR)
}

fn github_cache_dir(config_root: &Path, source_id: &str) -> PathBuf {
    market_dir(config_root)
        .join("github")
        .join(source_id)
        .join("repo")
}

fn registry_cache_path(config_root: &Path, source_id: &str) -> PathBuf {
    market_dir(config_root)
        .join("registry")
        .join(format!("{source_id}.json"))
}

fn registry_repo_cache_dir(config_root: &Path, source_id: &str, skill_id: &str) -> PathBuf {
    market_dir(config_root)
        .join("registry-repos")
        .join(source_id)
        .join(skill_id)
        .join("repo")
}

fn validate_source(source: &SkillSource) -> Result<(), String> {
    if !valid_skill_id(source.id()) {
        return Err(format!("无效的技能源编号：{}", source.id()));
    }
    match source {
        SkillSource::Local { path, .. } => {
            if path.trim().is_empty() {
                return Err("本地技能源缺少 path".into());
            }
        }
        SkillSource::GitHub { repo, .. } => {
            if repo.trim().is_empty() {
                return Err("GitHub 技能源缺少 repo".into());
            }
        }
        SkillSource::Registry { url, .. } => {
            let url = url.trim();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err("Registry 技能源 url 必须以 http:// 或 https:// 开头".into());
            }
        }
    }
    Ok(())
}

fn canonical_under(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let root = fs::canonicalize(root)
        .map_err(|error| format!("解析技能源目录 {} 失败：{error}", root.display()))?;
    let candidate = root.join(relative.trim_start_matches('/'));
    let canonical = fs::canonicalize(&candidate)
        .map_err(|error| format!("解析技能目录 {} 失败：{error}", candidate.display()))?;
    if !canonical.starts_with(&root) {
        return Err(format!("技能路径越界：{relative}"));
    }
    Ok(canonical)
}

pub fn read_sources(config_root: &Path) -> Result<Vec<SkillSource>, String> {
    let path = sources_path(config_root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
    let file: SourcesFile = serde_json::from_str(&text)
        .map_err(|error| format!("解析 {} 失败：{error}", path.display()))?;
    if file.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "不支持的技能源 schema_version={} (期望 {SCHEMA_VERSION})",
            file.schema_version
        ));
    }
    for source in &file.sources {
        validate_source(source)?;
    }
    Ok(file.sources)
}

fn write_sources(config_root: &Path, sources: Vec<SkillSource>) -> Result<(), String> {
    let path = sources_path(config_root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建 {} 失败：{error}", parent.display()))?;
    }
    let file = SourcesFile {
        schema_version: SCHEMA_VERSION,
        sources,
    };
    let text = serde_json::to_string_pretty(&file)
        .map_err(|error| format!("序列化技能源失败：{error}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|error| format!("写入 {} 失败：{error}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|error| format!("替换 {} 失败：{error}", path.display()))?;
    Ok(())
}

pub fn add_source(config_root: &Path, source: SkillSource) -> Result<Vec<SkillSource>, String> {
    validate_source(&source)?;
    let mut sources = read_sources(config_root)?;
    if sources.iter().any(|existing| existing.id() == source.id()) {
        return Err(format!("技能源 {} 已存在", source.id()));
    }
    sources.push(source);
    write_sources(config_root, sources.clone())?;
    Ok(sources)
}

pub fn remove_source(config_root: &Path, source_id: &str) -> Result<Vec<SkillSource>, String> {
    let mut sources = read_sources(config_root)?;
    let before = sources.len();
    sources.retain(|source| source.id() != source_id);
    if sources.len() == before {
        return Err(format!("技能源 {source_id} 不存在"));
    }
    write_sources(config_root, sources.clone())?;
    Ok(sources)
}

use super::skill_git::ensure_git_repo;
fn registry_fetch(url: &str) -> Result<RegistryIndex, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .build();
    let response = agent
        .get(url)
        .call()
        .map_err(|error| format!("请求 Registry {url} 失败：{error}"))?;
    let text = response
        .into_string()
        .map_err(|error| format!("读取 Registry 响应失败：{error}"))?;
    let index: RegistryIndex =
        serde_json::from_str(&text).map_err(|error| format!("解析 Registry 索引失败：{error}"))?;
    if !index.skills.is_empty()
        && index.schema_version != 0
        && index.schema_version != SCHEMA_VERSION
    {
        return Err(format!(
            "不支持的 Registry schema_version={} (期望 {SCHEMA_VERSION})",
            index.schema_version
        ));
    }
    for entry in &index.skills {
        if !valid_skill_id(&entry.name) {
            return Err(format!("Registry 技能编号不合法：{}", entry.name));
        }
    }
    Ok(index)
}

pub fn sync_source(
    config_root: &Path,
    source_id: Option<&str>,
) -> Result<Vec<SourceSyncReport>, String> {
    let sources = read_sources(config_root)?;
    let selected: Vec<&SkillSource> = match source_id {
        Some(id) => {
            let found = sources.iter().find(|source| source.id() == id);
            vec![found.ok_or_else(|| format!("技能源 {id} 不存在"))?]
        }
        None => sources.iter().collect(),
    };
    let mut reports = Vec::new();
    for source in selected {
        match source {
            SkillSource::Local { id, path } => {
                let root = PathBuf::from(path);
                if !root.is_dir() {
                    return Err(format!("本地技能源 {id} 路径不存在：{path}"));
                }
                let mut found = Vec::new();
                scan_skills(&root, "", 0, &mut found)?;
                reports.push(SourceSyncReport {
                    source_id: id.clone(),
                    kind: "local".into(),
                    skill_count: found.len(),
                    detail: root.to_string_lossy().into_owned(),
                });
            }
            SkillSource::GitHub {
                id,
                repo,
                branch,
                path,
            } => {
                let _ = ensure_git_repo(config_root, &format!("github/{id}"), repo, branch)?;
                let root = github_cache_dir(config_root, id).join(path.trim_start_matches('/'));
                let mut found = Vec::new();
                if root.is_dir() {
                    scan_skills(&root, path.trim_matches('/'), 0, &mut found)?;
                }
                reports.push(SourceSyncReport {
                    source_id: id.clone(),
                    kind: "github".into(),
                    skill_count: found.len(),
                    detail: format!(
                        "{repo}{}",
                        if branch.is_empty() {
                            String::new()
                        } else {
                            format!("@{branch}")
                        }
                    ),
                });
            }
            SkillSource::Registry { id, url } => {
                let index = registry_fetch(url)?;
                let path = registry_cache_path(config_root, id);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| format!("创建 {} 失败：{error}", parent.display()))?;
                }
                let text = serde_json::to_string_pretty(&index)
                    .map_err(|error| format!("序列化 Registry 缓存失败：{error}"))?;
                fs::write(&path, text)
                    .map_err(|error| format!("写入 {} 失败：{error}", path.display()))?;
                reports.push(SourceSyncReport {
                    source_id: id.clone(),
                    kind: "registry".into(),
                    skill_count: index.skills.len(),
                    detail: url.clone(),
                });
            }
        }
    }
    Ok(reports)
}

fn scan_skills(
    root: &Path,
    relative: &str,
    depth: usize,
    found: &mut Vec<FoundSkill>,
) -> Result<(), String> {
    if depth > 8 || !root.is_dir() {
        return Ok(());
    }
    let skill_file = root.join("SKILL.md");
    if skill_file.is_file() {
        let metadata = fs::symlink_metadata(&skill_file)
            .map_err(|error| format!("读取 {} 失败：{error}", skill_file.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!("SKILL.md 不能是符号链接：{}", skill_file.display()));
        }
        if metadata.len() > 2 * 1024 * 1024 {
            return Err(format!("SKILL.md 过大：{}", skill_file.display()));
        }
        let text = fs::read_to_string(&skill_file)
            .map_err(|error| format!("读取 {} 失败：{error}", skill_file.display()))?;
        let manifest =
            parse_skill_md(&text).map_err(|error| format!("{}: {error}", skill_file.display()))?;
        found.push(FoundSkill {
            manifest,
            path: if relative.is_empty() {
                ".".into()
            } else {
                relative.to_owned()
            },
        });
        return Ok(());
    }
    let mut entries = fs::read_dir(root)
        .map_err(|error| format!("读取目录 {} 失败：{error}", root.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("读取目录条目失败：{error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules") {
            continue;
        }
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| format!("读取 {} 失败：{error}", entry.path().display()))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            continue;
        }
        let next = if relative.is_empty() {
            name
        } else {
            format!("{relative}/{name}")
        };
        scan_skills(&entry.path(), &next, depth + 1, found)?;
    }
    Ok(())
}

fn read_registry_cache(
    config_root: &Path,
    source_id: &str,
) -> Result<Option<RegistryIndex>, String> {
    let path = registry_cache_path(config_root, source_id);
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
    let index: RegistryIndex = serde_json::from_str(&text)
        .map_err(|error| format!("解析 {} 失败：{error}", path.display()))?;
    Ok(Some(index))
}

fn query_matches(query: Option<&str>, skill_id: &str, title: &str, description: &str) -> bool {
    let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) else {
        return true;
    };
    let haystack = format!("{skill_id} {title} {description}").to_lowercase();
    query
        .split_whitespace()
        .any(|term| haystack.contains(&term.to_lowercase()))
}

fn candidate_from_found(
    source: &SkillSource,
    found: &FoundSkill,
    installed: &std::collections::HashMap<String, String>,
) -> MarketSkill {
    let skill_id = found.manifest.name.clone();
    MarketSkill {
        source_id: source.id().to_owned(),
        source_kind: source.kind().to_owned(),
        title: found.manifest.title.clone(),
        description: found.manifest.description.clone(),
        version: found.manifest.version.clone(),
        path: found.path.clone(),
        checksum: String::new(),
        installed: installed.contains_key(&skill_id),
        document_id: installed.get(&skill_id).cloned(),
        skill_id,
    }
}

pub fn search_market(
    config_root: &Path,
    query: Option<&str>,
    source_filter: Option<&str>,
) -> Result<MarketSearchResult, String> {
    let sources = read_sources(config_root)?;
    let installed: std::collections::HashMap<String, String> =
        skill_store::list_skills(config_root)
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter_map(|document| {
                document
                    .skill
                    .as_ref()
                    .map(|skill| (skill.skill_id.clone(), document.document_id.to_string()))
            })
            .collect();
    let mut skills = Vec::new();
    let mut pending_sources = Vec::new();
    let mut warnings = Vec::new();
    for source in &sources {
        if source_filter.is_some_and(|filter| filter != source.id()) {
            continue;
        }
        match source {
            SkillSource::Local { path, .. } => {
                let root = PathBuf::from(path);
                if !root.is_dir() {
                    warnings.push(format!("{}: 本地目录不存在：{path}", source.id()));
                    continue;
                }
                let mut found = Vec::new();
                if let Err(error) = scan_skills(&root, "", 0, &mut found) {
                    warnings.push(format!("{}: {error}", source.id()));
                    continue;
                }
                for item in &found {
                    if query_matches(
                        query,
                        &item.manifest.name,
                        &item.manifest.title,
                        &item.manifest.description,
                    ) {
                        skills.push(candidate_from_found(source, item, &installed));
                    }
                }
            }
            SkillSource::GitHub { id, path, .. } => {
                let cache = github_cache_dir(config_root, id);
                if !cache.join(".git").exists() {
                    pending_sources.push(id.clone());
                    continue;
                }
                let root = cache.join(path.trim_start_matches('/'));
                let mut found = Vec::new();
                if let Err(error) = scan_skills(&root, path.trim_matches('/'), 0, &mut found) {
                    warnings.push(format!("{id}: {error}"));
                    continue;
                }
                for item in &found {
                    if query_matches(
                        query,
                        &item.manifest.name,
                        &item.manifest.title,
                        &item.manifest.description,
                    ) {
                        skills.push(candidate_from_found(source, item, &installed));
                    }
                }
            }
            SkillSource::Registry { id, .. } => {
                let Some(index) = read_registry_cache(config_root, id)? else {
                    pending_sources.push(id.clone());
                    continue;
                };
                for entry in index.skills {
                    let title = if entry.title.is_empty() {
                        entry.name.clone()
                    } else {
                        entry.title
                    };
                    if !query_matches(query, &entry.name, &title, &entry.description) {
                        continue;
                    }
                    let installed_id = installed.get(&entry.name).cloned();
                    skills.push(MarketSkill {
                        source_id: id.clone(),
                        source_kind: "registry".into(),
                        skill_id: entry.name,
                        title,
                        description: entry.description,
                        version: entry.version,
                        path: entry.path,
                        checksum: entry.checksum,
                        installed: installed_id.is_some(),
                        document_id: installed_id,
                    });
                }
            }
        }
    }
    skills.sort_by(|left, right| {
        left.skill_id
            .cmp(&right.skill_id)
            .then(left.source_id.cmp(&right.source_id))
    });
    Ok(MarketSearchResult {
        skills,
        pending_sources,
        warnings,
    })
}

fn find_found_skill(
    root: &Path,
    base: &str,
    skill_id: &str,
    preferred_path: Option<&str>,
) -> Result<FoundSkill, String> {
    let mut found = Vec::new();
    scan_skills(root, base.trim_matches('/'), 0, &mut found)?;
    let mut matches: Vec<FoundSkill> = found
        .into_iter()
        .filter(|item| item.manifest.name == skill_id)
        .collect();
    if let Some(preferred) = preferred_path.filter(|path| !path.is_empty())
        && let Some(position) = matches.iter().position(|item| item.path == preferred)
    {
        return Ok(matches.remove(position));
    }
    match matches.len() {
        0 => Err(format!("未找到技能 {skill_id}")),
        1 => Ok(matches.remove(0)),
        _ => {
            let paths: Vec<String> = matches.iter().map(|item| item.path.clone()).collect();
            Err(format!("找到多个同名技能 {skill_id}：{}", paths.join(", ")))
        }
    }
}

pub fn install_from_source(
    config_root: &Path,
    source_id: &str,
    skill_id: &str,
    preferred_path: Option<&str>,
) -> Result<InstallOutcome, String> {
    let sources = read_sources(config_root)?;
    let source = sources
        .iter()
        .find(|source| source.id() == source_id)
        .ok_or_else(|| format!("技能源 {source_id} 不存在"))?;
    match source {
        SkillSource::Local { path, .. } => {
            let root = PathBuf::from(path);
            let found = find_found_skill(&root, "", skill_id, preferred_path)?;
            let dir = canonical_under(&root, &found.path)?;
            install_package(config_root, skill_id, "local", source_id, &found.path, &dir)
        }
        SkillSource::GitHub { id, path, .. } => {
            let cache = github_cache_dir(config_root, id);
            if !cache.join(".git").exists() {
                let _ = sync_source(config_root, Some(id))?;
            }
            let root = canonical_under(&cache, path)?;
            let found = find_found_skill(&root, "", skill_id, preferred_path)?;
            let dir = canonical_under(&cache, &found.path)?;
            install_package(
                config_root,
                skill_id,
                "github",
                source_id,
                &found.path,
                &dir,
            )
        }
        SkillSource::Registry { id, .. } => {
            let index = match read_registry_cache(config_root, id)? {
                Some(index) => index,
                None => {
                    let _ = sync_source(config_root, Some(id))?;
                    read_registry_cache(config_root, id)?
                        .ok_or_else(|| format!("Registry 源 {id} 缓存缺失"))?
                }
            };
            let entry = index
                .skills
                .into_iter()
                .find(|entry| entry.name == skill_id)
                .ok_or_else(|| format!("Registry 源 {id} 中没有技能 {skill_id}"))?;
            if entry.repository.trim().is_empty() {
                return Err(format!("Registry 技能 {skill_id} 缺少 repository"));
            }
            let repo_dir = ensure_git_repo(
                config_root,
                &format!("registry-repos/{id}/{skill_id}"),
                &entry.repository,
                &entry.branch,
            )?;
            let scan_root = canonical_under(&repo_dir, &entry.path)?;
            let found = find_found_skill(&scan_root, "", skill_id, None)?;
            let dir = canonical_under(&repo_dir, &found.path)?;
            let package = super::skill_bundle::load_package(&dir)?;
            if !entry.checksum.trim().is_empty() && entry.checksum.trim() != package.checksum {
                return Err(format!(
                    "Registry 技能 {skill_id} checksum 不匹配：期望 {}，实际 {}",
                    entry.checksum.trim(),
                    package.checksum
                ));
            }
            install_package(config_root, skill_id, "registry", source_id, skill_id, &dir)
        }
    }
}

pub fn update_skill(
    config_root: &Path,
    skill_id: &str,
    force: bool,
) -> Result<InstallOutcome, String> {
    let document = skill_store::read_skill(config_root, skill_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("技能不存在：{skill_id}"))?;
    let skill = document
        .skill
        .as_ref()
        .ok_or_else(|| format!("技能 {skill_id} 缺少技能元数据"))?;
    if skill.source_uri.is_empty() {
        return Err(format!("技能 {skill_id} 没有记录市场来源，无法更新"));
    }
    let locally_modified =
        skill.locally_modified || (!skill.source_uri.is_empty() && skill.checksum.is_empty());
    if locally_modified && !force {
        return Err(format!(
            "技能 {skill_id} 已被本地修改，继续更新会覆盖本地内容；确认覆盖请设置 force=true"
        ));
    }
    let preferred = if skill.source_kind == "registry" {
        None
    } else {
        Some(skill.source_ref.as_str())
    };
    install_from_source(config_root, &skill.source_uri, skill_id, preferred)
}

#[cfg(test)]
#[path = "skill_market_tests.rs"]
mod tests;
