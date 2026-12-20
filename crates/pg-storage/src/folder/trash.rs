use super::paths::{ensure_dir, regular_entry, unused, valid_name, write_new};
use super::{CANVAS_DIR, MANIFEST_FILE, ProjectId, SqliteProjectStore, read_manifest};
use crate::error;
use pg_error::AppResult;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

const TRASH: &str = ".graphite-trash";
const RECORD: &str = ".restore.json";

fn original_location(root: &Path) -> AppResult<(&Path, &str)> {
    let parent = root
        .parent()
        .ok_or_else(|| error::invalid("Missing project parent"))?;
    let name = root
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| error::invalid("Invalid project path"))?;
    valid_name(name)?;
    let raw = root
        .to_str()
        .ok_or_else(|| error::invalid("Invalid UTF-8 path"))?;
    if !root.is_absolute()
        || raw.ends_with(std::path::is_separator)
        || raw
            .split(std::path::is_separator)
            .any(|s| matches!(s, "." | ".."))
    {
        return Err(error::invalid(
            "Expected an absolute path ending in the project folder name",
        ));
    }
    for part in parent.components() {
        if let Component::Normal(piece) = part {
            let piece = piece
                .to_str()
                .ok_or_else(|| error::invalid("Invalid UTF-8 path"))?;
            if piece.eq_ignore_ascii_case(TRASH) || piece.eq_ignore_ascii_case(".graphite") {
                return Err(error::invalid(
                    "Cannot move a project inside Graphite internal directories",
                ));
            }
            #[cfg(windows)]
            if piece.ends_with(['.', ' ']) || piece.contains(':') {
                return Err(error::invalid("Ambiguous Windows project path"));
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
                return Err(error::invalid("Unsupported Windows device path"));
            }
        }
    }
    for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        require_dir(dir)?;
    }
    Ok((parent, name))
}

fn require_dir(path: &Path) -> AppResult<()> {
    if !regular_entry(path)? || !path.is_dir() {
        return Err(error::not_found(format!(
            "Missing directory: {}",
            path.display()
        )));
    }
    Ok(())
}

fn check_project(root: &Path, expected_id: ProjectId) -> AppResult<()> {
    require_dir(root)?;
    let canonical = root.canonicalize().map_err(|e| error::io_at(root, e))?;
    let current = std::env::current_dir().map_err(|e| error::io_at(Path::new("."), e))?;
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
            return Err(error::invalid(
                "Cannot move a working, home or temporary directory or its ancestors",
            ));
        }
    }
    let manifest_path = root.join(MANIFEST_FILE);
    if !regular_entry(&manifest_path)? || !manifest_path.is_file() {
        return Err(error::not_found("Missing project manifest"));
    }
    let manifest = read_manifest(root)?;
    if manifest.id != expected_id || manifest.id.get().is_nil() {
        return Err(error::stale("Project identity mismatch"));
    }
    valid_name(&manifest.name)?;
    require_dir(&root.join(CANVAS_DIR))?;

    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| error::io_at(&dir, e))? {
            let entry = entry.map_err(|e| error::io_at(&dir, e))?;
            let path = entry.path();
            if !regular_entry(&path)? {
                return Err(error::stale(format!(
                    "Entry disappeared: {}",
                    path.display()
                )));
            }
            if entry
                .file_type()
                .map_err(|e| error::io_at(&path, e))?
                .is_dir()
            {
                pending.push(path);
            }
        }
    }
    Ok(())
}

fn record(original: &Path, id: ProjectId) -> serde_json::Value {
    serde_json::json!({"original_path": original, "project_id": id})
}

fn move_project(from: &Path, to: &Path) -> AppResult<()> {
    unused(to)?;
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    let result = {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
    };
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    let result = fs::rename(from, to);
    result.map_err(|e| error::io_at(from, e).with_field("destination", to.display().to_string()))
}

fn cleanup_entry(entry: &Path) {
    let _ = fs::remove_file(entry.join(RECORD));
    let _ = fs::remove_dir(entry);
}

impl SqliteProjectStore {
    /// Move a closed folder project into a unique sibling trash entry.
    /// Keep the returned directory and the original absolute path for restoration.
    pub fn trash_project_folder(root: &Path, expected_id: ProjectId) -> AppResult<PathBuf> {
        let (parent, name) = original_location(root)?;
        check_project(root, expected_id)?;
        let trash = parent.join(TRASH);
        ensure_dir(&trash)?;
        let entry = trash.join(ProjectId::new().to_string());
        fs::create_dir(&entry).map_err(|e| error::io_at(&entry, e))?;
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
    ) -> AppResult<()> {
        let (parent, name) = original_location(original)?;
        let trash = parent.join(TRASH);
        let id = trashed
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .ok_or_else(|| error::invalid("Missing trash entry"))?;
        let entry_id = ProjectId::parse(id)
            .map_err(|e| error::corrupt("Invalid trash entry ID").with_source(e))?;
        let entry = trash.join(entry_id.to_string());
        let source = entry.join(name);
        if source.as_os_str() != trashed.as_os_str() {
            return Err(error::invalid("Unexpected trash location"));
        }
        require_dir(&trash)?;
        require_dir(&entry)?;
        let path = entry.join(RECORD);
        if !regular_entry(&path)? || !path.is_file() {
            return Err(error::not_found("Missing trash record"));
        }
        let bytes = fs::read(&path).map_err(|e| error::io_at(&path, e))?;
        let saved: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| error::json("invalid trash record", e))?;
        if saved != record(original, expected_id) {
            return Err(error::corrupt(
                "Trash record does not match project or original location",
            ));
        }
        check_project(&source, expected_id)?;
        move_project(&source, original)?;
        cleanup_entry(&entry);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
