use std::{
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

use pg_error::AppResult;
use tempfile::NamedTempFile;

use crate::error;

pub(super) fn valid_name(name: &str) -> AppResult<()> {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (base.len() == 4
        && (base.starts_with("COM") || base.starts_with("LPT"))
        && base.as_bytes()[3].is_ascii_digit());
    if name.is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name.starts_with('.')
        || reserved
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
    {
        return Err(error::invalid(format!(
            "Invalid file or folder name: {name:?}"
        )));
    }
    Ok(())
}

pub(super) fn validate_path(relative: &Path) -> AppResult<()> {
    if relative.as_os_str().is_empty() {
        return Err(error::invalid("A relative path is required"));
    }
    for part in relative.components() {
        let Component::Normal(piece) = part else {
            return Err(error::invalid("Path must be inside the project"));
        };
        let piece = piece
            .to_str()
            .ok_or_else(|| error::invalid("Invalid UTF-8 path"))?;
        valid_name(piece)?;
    }
    Ok(())
}

pub(crate) fn is_canvas(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("graphite"))
}

pub(crate) fn regular_entry(path: &Path) -> AppResult<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(windows)]
            let link = {
                use std::os::windows::fs::MetadataExt;
                meta.file_attributes() & 0x400 != 0
            };
            #[cfg(not(windows))]
            let link = meta.is_symlink();
            if link {
                return Err(error::invalid(format!(
                    "Linked project entry is not supported: {}",
                    path.display()
                )));
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(error::io_at(path, e)),
    }
}

pub(super) fn child(root: &Path, relative: &Path) -> AppResult<PathBuf> {
    validate_path(relative)?;
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        regular_entry(&path)?;
    }
    Ok(path)
}

pub(super) fn ensure_dir(path: &Path) -> AppResult<()> {
    if !regular_entry(path)? {
        fs::create_dir(path).map_err(|e| error::io_at(path, e))?;
    }
    if !path.is_dir() {
        return Err(error::invalid(format!(
            "Not a directory: {}",
            path.display()
        )));
    }
    Ok(())
}

pub(super) fn unused(path: &Path) -> AppResult<()> {
    if regular_entry(path)? {
        return Err(error::invalid(format!(
            "Already exists: {}",
            path.display()
        )));
    }
    Ok(())
}

pub(crate) fn prepare_file(target: &Path, bytes: &[u8]) -> AppResult<NamedTempFile> {
    let folder = target
        .parent()
        .ok_or_else(|| error::invalid("Missing file parent"))?;
    let mut temp = NamedTempFile::new_in(folder).map_err(|e| error::io_at(target, e))?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| error::io_at(target, e))?;
    Ok(temp)
}

fn staged(target: &Path, bytes: &[u8], overwrite: bool) -> AppResult<()> {
    let temp = prepare_file(target, bytes)?;
    let result = if overwrite {
        temp.persist(target)
    } else {
        temp.persist_noclobber(target)
    };
    result
        .map(|_| ())
        .map_err(|e| error::io_at(target, e.error))
}

pub(crate) fn write_atomic(target: &Path, bytes: &[u8]) -> AppResult<()> {
    staged(target, bytes, true)
}

pub(in crate::sqlite_store) fn write_new(target: &Path, bytes: &[u8]) -> AppResult<()> {
    staged(target, bytes, false)
}

pub(super) fn portable(relative: &Path) -> AppResult<String> {
    validate_path(relative)?;
    Ok(relative
        .to_str()
        .ok_or_else(|| error::invalid("Invalid UTF-8 path"))?
        .replace('\\', "/"))
}
