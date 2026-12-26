use std::fs;
use std::io;
use std::path::Path;

pub(crate) fn local_root(path: &Path) -> bool {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        return matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_));
    }
    let text = path.as_os_str().to_string_lossy();
    !text.is_empty() && !text.starts_with("//") && !text.starts_with(r"\\") && !text.contains("://")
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
