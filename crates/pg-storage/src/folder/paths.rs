use std::{
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

use tempfile::NamedTempFile;

pub(super) fn valid_name(name: &str) -> Result<(), String> {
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
        return Err(format!("Invalid file or folder name: {name:?}"));
    }
    Ok(())
}

pub(super) fn validate_path(relative: &Path) -> Result<(), String> {
    if relative.as_os_str().is_empty() {
        return Err("A relative path is required".into());
    }
    for part in relative.components() {
        let Component::Normal(piece) = part else {
            return Err("Path must be inside the project".into());
        };
        valid_name(piece.to_str().ok_or("Invalid UTF-8 path")?)?;
    }
    Ok(())
}

pub(super) fn is_canvas(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("graphite"))
}

pub(crate) fn regular_entry(path: &Path) -> Result<bool, String> {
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
                return Err(format!(
                    "Linked project entry is not supported: {}",
                    path.display()
                ));
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub(super) fn child(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    validate_path(relative)?;
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        regular_entry(&path)?;
    }
    Ok(path)
}

pub(super) fn ensure_dir(path: &Path) -> Result<(), String> {
    if !regular_entry(path)? {
        fs::create_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if !path.is_dir() {
        return Err(format!("Not a directory: {}", path.display()));
    }
    Ok(())
}

pub(super) fn unused(path: &Path) -> Result<(), String> {
    if regular_entry(path)? {
        return Err(format!("Already exists: {}", path.display()));
    }
    Ok(())
}

pub(crate) fn prepare_file(target: &Path, bytes: &[u8]) -> Result<NamedTempFile, String> {
    let folder = target.parent().ok_or("Missing file parent")?;
    let mut temp =
        NamedTempFile::new_in(folder).map_err(|e| format!("{}: {e}", target.display()))?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(temp)
}

fn staged(target: &Path, bytes: &[u8], overwrite: bool) -> Result<(), String> {
    let temp = prepare_file(target, bytes)?;
    let result = if overwrite {
        temp.persist(target)
    } else {
        temp.persist_noclobber(target)
    };
    result
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", target.display()))
}

pub(crate) fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    staged(target, bytes, true)
}

pub(in crate::sqlite_store) fn write_new(target: &Path, bytes: &[u8]) -> Result<(), String> {
    staged(target, bytes, false)
}

pub(super) fn portable(relative: &Path) -> Result<String, String> {
    validate_path(relative)?;
    Ok(relative
        .to_str()
        .ok_or("Invalid UTF-8 path")?
        .replace('\\', "/"))
}
