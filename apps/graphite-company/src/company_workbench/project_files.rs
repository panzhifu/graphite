//! Jailed filesystem operations for the project review panel.
//!
//! The UI can browse a registered project directory, read UTF-8 text files and
//! save edits atomically. Every user save is recorded in the company audit log.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use pg_tool_runtime::file_locks;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 500;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".next",
    ".venv",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub path: String,
    pub content: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProjectFile {
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub changed: bool,
    pub audit_recorded: bool,
    pub audit_error: Option<String>,
}

fn canonical_root(root: &str) -> Result<PathBuf, String> {
    let path =
        fs::canonicalize(root).map_err(|error| format!("无法解析项目目录 {root}：{error}"))?;
    if !path.is_dir() {
        return Err(format!("项目根不是目录：{root}"));
    }
    Ok(path)
}

fn normalize_relative(relative: &str) -> Result<PathBuf, String> {
    let mut normalized = PathBuf::new();
    if relative.is_empty() {
        return Ok(normalized);
    }
    if relative.contains('\\') || relative.contains('\0') {
        return Err("路径包含非法字符".into());
    }
    for part in relative.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!("路径不合法：{relative}"));
        }
        if part.contains(':') {
            return Err(format!("路径不合法：{relative}"));
        }
        normalized.push(part);
    }
    Ok(normalized)
}

fn ensure_no_symlink_components(root: &Path, relative: &Path) -> Result<(), String> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let name = component
            .as_os_str()
            .to_str()
            .ok_or_else(|| "路径包含非 UTF-8 名称".to_owned())?;
        current.push(name);
        let metadata = fs::symlink_metadata(&current)
            .map_err(|error| format!("访问 {} 失败：{error}", current.display()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!("不允许通过符号链接访问：{}", current.display()));
        }
    }
    Ok(())
}

fn resolve_existing(root: &Path, relative: &str) -> Result<(PathBuf, PathBuf), String> {
    let rel = normalize_relative(relative)?;
    if rel.as_os_str().is_empty() {
        return Err("文件路径不能为空".into());
    }
    ensure_no_symlink_components(root, &rel)?;
    let path = root.join(&rel);
    let canonical = fs::canonicalize(&path)
        .map_err(|error| format!("解析文件 {} 失败：{error}", path.display()))?;
    if !canonical.starts_with(root) {
        return Err("路径越界".into());
    }
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| format!("读取文件状态 {} 失败：{error}", path.display()))?;
    if metadata.file_type().is_symlink() {
        return Err(format!("不允许访问符号链接：{relative}"));
    }
    if !metadata.is_file() {
        return Err(format!("不是普通文件：{relative}"));
    }
    Ok((path, rel))
}

fn resolve_directory(root: &Path, relative: &str) -> Result<(PathBuf, String), String> {
    let rel = normalize_relative(relative)?;
    ensure_no_symlink_components(root, &rel)?;
    let path = if rel.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(&rel)
    };
    let canonical = fs::canonicalize(&path)
        .map_err(|error| format!("解析目录 {} 失败：{error}", path.display()))?;
    if !canonical.starts_with(root) {
        return Err("路径越界".into());
    }
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| format!("读取目录状态 {} 失败：{error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!("不是目录：{relative}"));
    }
    Ok((path, relative.to_owned()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// List direct children of a project directory, sorted directories first.
pub fn list_directory(root: &str, relative: &str) -> Result<Vec<ProjectEntry>, String> {
    let canonical = canonical_root(root)?;
    let (dir, base) = resolve_directory(&canonical, relative)?;
    let mut entries = fs::read_dir(&dir)
        .map_err(|error| format!("读取目录 {} 失败：{error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("读取目录条目失败：{error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut out = Vec::new();
    for entry in entries {
        if out.len() >= MAX_LIST_ENTRIES {
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| format!("读取 {} 失败：{error}", entry.path().display()))?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        let is_dir = metadata.is_dir();
        if is_dir && SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        if !is_dir && !metadata.is_file() {
            continue;
        }
        let path = if base.is_empty() {
            name.clone()
        } else {
            format!("{base}/{name}")
        };
        out.push(ProjectEntry { name, path, is_dir });
    }
    out.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(out)
}

/// Recursively search project file names for a case-insensitive substring.
pub fn search_files(
    root: &str,
    query: &str,
    max_depth: usize,
    limit: usize,
) -> Result<Vec<ProjectEntry>, String> {
    let canonical = canonical_root(root)?;
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    search_files_in(&canonical, "", 0, max_depth, limit, &needle, &mut out)?;
    Ok(out)
}

fn search_files_in(
    root: &Path,
    base: &str,
    depth: usize,
    max_depth: usize,
    limit: usize,
    needle: &str,
    out: &mut Vec<ProjectEntry>,
) -> Result<(), String> {
    if out.len() >= limit {
        return Ok(());
    }
    let entries = list_directory(root.to_string_lossy().as_ref(), base)?;
    for entry in entries {
        if out.len() >= limit {
            break;
        }
        if entry.name.to_lowercase().contains(needle) {
            out.push(entry.clone());
        }
        if entry.is_dir && depth < max_depth {
            search_files_in(root, &entry.path, depth + 1, max_depth, limit, needle, out)?;
        }
    }
    Ok(())
}

/// Read an existing UTF-8 text file from a project directory.
pub fn read_text_file(root: &str, relative: &str) -> Result<ProjectFile, String> {
    let canonical = canonical_root(root)?;
    let (path, rel) = resolve_existing(&canonical, relative)?;
    let _lock = file_locks().lock_path_blocking(&path);
    let metadata = fs::metadata(&path).map_err(|error| format!("读取文件状态失败：{error}"))?;
    if metadata.len() as usize > MAX_FILE_BYTES {
        return Err(format!(
            "文件过大（{} 字节 > {MAX_FILE_BYTES} 字节），无法在编辑器中打开",
            metadata.len()
        ));
    }
    let bytes = fs::read(&path).map_err(|error| format!("读取文件失败：{error}"))?;
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        return Err("二进制文件无法在编辑器中打开".into());
    }
    let content =
        String::from_utf8(bytes.clone()).map_err(|_| "文件不是有效的 UTF-8 文本".to_owned())?;
    Ok(ProjectFile {
        path: rel.to_string_lossy().replace('\\', "/"),
        content,
        sha256: sha256_hex(&bytes),
        size_bytes: bytes.len() as u64,
    })
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| "文件没有父目录".to_owned())?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temp = parent.join(format!(
        ".{}.tmp-{}-{stamp}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file"),
        std::process::id()
    ));
    let permissions = fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());
    fs::write(&temp, bytes).map_err(|error| format!("写入临时文件失败：{error}"))?;
    if let Some(permissions) = permissions {
        let _ = fs::set_permissions(&temp, permissions);
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(format!("替换文件失败：{error}"));
    }
    Ok(())
}

/// Save a text file edit atomically and record a company audit entry.
pub fn save_text_file(
    config_root: &Path,
    root: &str,
    project_id: &str,
    relative: &str,
    content: &str,
    expected_sha256: Option<&str>,
) -> Result<SavedProjectFile, String> {
    if content.len() > MAX_FILE_BYTES {
        return Err(format!(
            "内容过大（{} 字节 > {MAX_FILE_BYTES} 字节）",
            content.len()
        ));
    }
    let canonical = canonical_root(root)?;
    let (path, rel) = resolve_existing(&canonical, relative)?;
    let _lock = file_locks().lock_path_blocking(&path);
    let old_bytes = fs::read(&path).map_err(|error| format!("读取原文件失败：{error}"))?;
    let old_sha = sha256_hex(&old_bytes);
    if let Some(expected) = expected_sha256
        && expected != old_sha
    {
        return Err("文件已被外部修改，请重新加载后再保存".into());
    }
    let new_bytes = content.as_bytes();
    let new_sha = sha256_hex(new_bytes);
    let rel_display = rel.to_string_lossy().replace('\\', "/");
    if old_bytes == new_bytes {
        return Ok(SavedProjectFile {
            path: rel_display,
            sha256: new_sha,
            size_bytes: new_bytes.len() as u64,
            changed: false,
            audit_recorded: false,
            audit_error: None,
        });
    }
    atomic_write(&path, new_bytes)?;
    let detail = format!(
        "project_id={project_id} path={rel_display} bytes_before={} bytes_after={} sha256_before={old_sha} sha256_after={new_sha}",
        old_bytes.len(),
        new_bytes.len()
    );
    let database = config_root.join("agent-company").join("agent_company.db");
    let audit_result = pg_employee::memory_audit::record_memory_audit(
        &database,
        "operator",
        &format!("project:{project_id}:{rel_display}"),
        "project.file.edit",
        Some("developer.fs.write"),
        Some(&detail),
    );
    let (audit_recorded, audit_error) = match audit_result {
        Ok(()) => (true, None),
        Err(error) => (false, Some(error)),
    };
    Ok(SavedProjectFile {
        path: rel_display,
        sha256: new_sha,
        size_bytes: new_bytes.len() as u64,
        changed: true,
        audit_recorded,
        audit_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_directories_skips_build_dirs_and_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("README.md"), "hello").unwrap();
        fs::write(root.join("src/lib.rs"), "pub fn x() {}").unwrap();
        let entries = list_directory(&root.to_string_lossy(), "").unwrap();
        assert_eq!(
            entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            vec!["src", "README.md"]
        );
        assert!(entries[0].is_dir);
        let nested = list_directory(&root.to_string_lossy(), "src").unwrap();
        assert_eq!(nested[0].path, "src/lib.rs");
        assert!(list_directory(&root.to_string_lossy(), "../").is_err());
        assert!(read_text_file(&root.to_string_lossy(), "../etc/passwd").is_err());
        assert!(read_text_file(&root.to_string_lossy(), "target").is_err());
    }

    #[test]
    fn saves_text_file_with_optimistic_hash_and_audit_record() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let root = dir.path().join("project");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("main.rs");
        fs::write(&path, "fn main() {}\n").unwrap();
        let loaded = read_text_file(&root.to_string_lossy(), "main.rs").unwrap();
        let saved = save_text_file(
            &config,
            &root.to_string_lossy(),
            "PRJ-0001",
            "main.rs",
            "fn main() { println!(\"hi\"); }\n",
            Some(&loaded.sha256),
        )
        .unwrap();
        assert!(saved.changed);
        assert!(saved.audit_recorded);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "fn main() { println!(\"hi\"); }\n"
        );
        let stale = save_text_file(
            &config,
            &root.to_string_lossy(),
            "PRJ-0001",
            "main.rs",
            "changed again\n",
            Some(&loaded.sha256),
        )
        .unwrap_err();
        assert!(stale.contains("外部修改"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "fn main() { println!(\"hi\"); }\n"
        );
        let connection =
            rusqlite::Connection::open(config.join("agent-company/agent_company.db")).unwrap();
        let row: (String, String, String, Option<String>) = connection
            .query_row(
                "SELECT actor, target, action, capability FROM company_permission_audit WHERE action = 'project.file.edit' ORDER BY id DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row.0, "operator");
        assert_eq!(row.1, "project:PRJ-0001:main.rs");
        assert_eq!(row.2, "project.file.edit");
        assert_eq!(row.3.as_deref(), Some("developer.fs.write"));
    }

    #[test]
    fn rejects_binary_and_symlink_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("binary.bin"), [0u8, 1, 2, 3]).unwrap();
        assert!(read_text_file(&root.to_string_lossy(), "binary.bin").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(root.join("binary.bin"), root.join("link.bin")).unwrap();
            assert!(read_text_file(&root.to_string_lossy(), "link.bin").is_err());
        }
    }
}
