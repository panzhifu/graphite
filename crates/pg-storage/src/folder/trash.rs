use super::paths::{ensure_dir, regular_entry, unused, valid_name, write_new};
use super::{CANVAS_DIR, MANIFEST_FILE, ProjectId, SqliteProjectStore, read_manifest};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

const TRASH: &str = ".graphite-trash";
const RECORD: &str = ".restore.json";

fn original_location(root: &Path) -> Result<(&Path, &str), String> {
    let parent = root.parent().ok_or("Missing project parent")?;
    let name = root
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Invalid project path")?;
    valid_name(name)?;
    let raw = root.to_str().ok_or("Invalid UTF-8 path")?;
    if !root.is_absolute()
        || raw.ends_with(std::path::is_separator)
        || raw
            .split(std::path::is_separator)
            .any(|s| matches!(s, "." | ".."))
    {
        return Err("Expected an absolute path ending in the project folder name".into());
    }
    for part in parent.components() {
        if let Component::Normal(piece) = part {
            let piece = piece.to_str().ok_or("Invalid UTF-8 path")?;
            if piece.eq_ignore_ascii_case(TRASH) || piece.eq_ignore_ascii_case(".graphite") {
                return Err("Cannot move a project inside Graphite internal directories".into());
            }
            #[cfg(windows)]
            if piece.ends_with(['.', ' ']) || piece.contains(':') {
                return Err("Ambiguous Windows project path".into());
            }
        }
        #[cfg(windows)]
        if let Component::Prefix(prefix) = part {
            use std::path::Prefix;
            if !matches!(
                prefix.kind(),
                Prefix::Disk(_)
                    | Prefix::VerbatimDisk(_)
                    | Prefix::UNC(..)
                    | Prefix::VerbatimUNC(..)
            ) {
                return Err("Unsupported Windows device path".into());
            }
        }
    }
    for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        require_dir(dir)?;
    }
    Ok((parent, name))
}

fn require_dir(path: &Path) -> Result<(), String> {
    if !regular_entry(path)? || !path.is_dir() {
        return Err(format!("Missing directory: {}", path.display()));
    }
    Ok(())
}

fn check_project(root: &Path, expected_id: ProjectId) -> Result<(), String> {
    require_dir(root)?;
    let canonical = root.canonicalize().map_err(|e| e.to_string())?;
    let current = std::env::current_dir().map_err(|e| e.to_string())?;
    for protected in [
        Some(current),
        std::env::home_dir(),
        Some(std::env::temp_dir()),
    ]
    .into_iter()
    .flatten()
    {
        if protected.starts_with(root)
            || protected
                .canonicalize()
                .is_ok_and(|path| path.starts_with(&canonical))
        {
            return Err(
                "Cannot move a working, home or temporary directory or its ancestors".into(),
            );
        }
    }
    let manifest_path = root.join(MANIFEST_FILE);
    if !regular_entry(&manifest_path)? || !manifest_path.is_file() {
        return Err("Missing project manifest".into());
    }
    let manifest = read_manifest(root)?;
    if manifest.id != expected_id || manifest.id.get().is_nil() {
        return Err("Project identity mismatch".into());
    }
    valid_name(&manifest.name)?;
    require_dir(&root.join(CANVAS_DIR))?;

    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if !regular_entry(&path)? {
                return Err(format!("Entry disappeared: {}", path.display()));
            }
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(())
}

fn record(original: &Path, id: ProjectId) -> serde_json::Value {
    serde_json::json!({"original_path": original, "project_id": id})
}

fn move_project(from: &Path, to: &Path) -> Result<(), String> {
    unused(to)?;
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    let result = {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
    };
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    let result = fs::rename(from, to);
    result.map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))
}

fn cleanup_entry(entry: &Path) {
    let _ = fs::remove_file(entry.join(RECORD));
    let _ = fs::remove_dir(entry);
}

impl SqliteProjectStore {
    /// Move a closed folder project into a unique sibling trash entry.
    /// Keep the returned directory and the original absolute path for restoration.
    pub fn trash_project_folder(root: &Path, expected_id: ProjectId) -> Result<PathBuf, String> {
        let (parent, name) = original_location(root)?;
        check_project(root, expected_id)?;
        let trash = parent.join(TRASH);
        ensure_dir(&trash)?;
        let entry = trash.join(ProjectId::new().to_string());
        fs::create_dir(&entry).map_err(|e| format!("{}: {e}", entry.display()))?;
        let target = entry.join(name);
        if let Err(e) = write_new(
            &entry.join(RECORD),
            record(root, expected_id).to_string().as_bytes(),
        ) {
            let _ = fs::remove_dir(&entry);
            return Err(e);
        }
        if let Err(e) = move_project(root, &target) {
            cleanup_entry(&entry);
            return Err(e);
        }
        Ok(target)
    }

    /// Restore only to the recorded original path, leaving conflicts untouched.
    pub fn restore_project_folder(
        trashed: &Path,
        original: &Path,
        expected_id: ProjectId,
    ) -> Result<(), String> {
        let (parent, name) = original_location(original)?;
        let trash = parent.join(TRASH);
        let id = trashed
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .ok_or("Missing trash entry")?;
        let entry = trash.join(ProjectId::parse(id).map_err(|e| e.to_string())?.to_string());
        let source = entry.join(name);
        if source.as_os_str() != trashed.as_os_str() {
            return Err("Unexpected trash location".into());
        }
        require_dir(&trash)?;
        require_dir(&entry)?;
        let path = entry.join(RECORD);
        if !regular_entry(&path)? || !path.is_file() {
            return Err("Missing trash record".into());
        }
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let saved: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if saved != record(original, expected_id) {
            return Err("Trash record does not match project or original location".into());
        }
        check_project(&source, expected_id)?;
        move_project(&source, original)?;
        cleanup_entry(&entry);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
