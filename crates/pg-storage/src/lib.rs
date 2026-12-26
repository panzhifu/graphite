//! Local-first persistence and cloud sync for Graphite documents.

mod canvas_file;
mod error;

pub mod asset_library;
pub mod project;
pub mod recovery;
pub mod sqlite_schema;
pub mod sqlite_store;
pub mod store;
pub mod sync_engine;

use pg_error::{AppError, AppResult, ErrorCode};

pub use asset_library::{AssetEntry, AssetKind, OrphanAsset};
pub use canvas_file::CanvasFile;
pub use project::{ASSET_DIR, CANVAS_DIR, MANIFEST_FILE, ProjectStore};
pub use recovery::{AutosaveStore, PendingSnapshot, RecoveryEntry};
pub use sqlite_schema::{
    SCHEMA_VERSION, current_schema_version, migrate as migrate_sqlite,
    open_and_migrate as open_sqlite,
};
pub use sqlite_store::SqliteProjectStore;
pub use store::{DocumentStore, EXTENSION, FileSystemStore};
pub use sync_engine::{
    CloudStore, InMemoryCloud, SyncCursorDirection, SyncCursorStore, SyncEngine, SyncReport,
};

/// Read an image selected through the desktop file picker.
pub fn read_image(path: &std::path::Path) -> AppResult<(String, Vec<u8>)> {
    read_asset(path, AssetKind::Image, "image")
}

/// Read a video selected through the desktop file picker.
pub fn read_video(path: &std::path::Path) -> AppResult<(String, Vec<u8>)> {
    read_asset(path, AssetKind::Video, "video")
}

/// Read an audio file selected through the desktop file picker.
pub fn read_audio(path: &std::path::Path) -> AppResult<(String, Vec<u8>)> {
    read_asset(path, AssetKind::Audio, "audio")
}

fn read_asset(
    path: &std::path::Path,
    kind: AssetKind,
    label: &str,
) -> AppResult<(String, Vec<u8>)> {
    let mime = sqlite_store::folder::assets::mime(path);
    if AssetKind::from_mime(mime) != kind {
        return Err(AppError::new(
            ErrorCode::InvalidFile,
            format!("Unsupported {label} format"),
        )
        .with_field("path", path.display().to_string()));
    }
    let bytes = std::fs::read(path).map_err(|e| error::io_at(path, e))?;
    if bytes.is_empty() {
        return Err(
            AppError::new(ErrorCode::InvalidFile, format!("Empty {label} file"))
                .with_field("path", path.display().to_string()),
        );
    }
    Ok((mime.to_owned(), bytes))
}
