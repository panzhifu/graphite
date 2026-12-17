//! Local-first persistence and cloud sync for Graphite documents.

pub mod asset_library;
pub mod project;
pub mod recovery;
pub mod sqlite_schema;
pub mod sqlite_store;
pub mod store;
pub mod sync_engine;

pub use asset_library::{AssetEntry, AssetKind, OrphanAsset};
pub use project::{ASSET_DIR, CANVAS_DIR, MANIFEST_FILE, ProjectStore};
pub use recovery::{AutosaveStore, PendingSnapshot, RecoveryEntry, RecoveryReadError};
pub use sqlite_schema::{
    SCHEMA_VERSION, current_schema_version, migrate as migrate_sqlite,
    open_and_migrate as open_sqlite,
};
pub use sqlite_store::SqliteProjectStore;
pub use store::{DocumentStore, EXTENSION, FileSystemStore};
pub use sync_engine::{CloudStore, InMemoryCloud, SyncEngine, SyncReport};

/// Read an image selected through the desktop file picker.
pub fn read_image(path: &std::path::Path) -> Result<(String, Vec<u8>), String> {
    let mime = sqlite_store::folder::assets::mime(path);
    if AssetKind::from_mime(mime) != AssetKind::Image {
        return Err("Unsupported image format".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.is_empty() {
        return Err("Empty image file".into());
    }
    Ok((mime.to_owned(), bytes))
}
