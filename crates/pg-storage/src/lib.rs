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
pub use recovery::{AutosaveStore, RecoveryEntry};
pub use sqlite_schema::{
    SCHEMA_VERSION, current_schema_version, migrate as migrate_sqlite,
    open_and_migrate as open_sqlite,
};
pub use sqlite_store::SqliteProjectStore;
pub use store::{DocumentStore, EXTENSION, FileSystemStore};
pub use sync_engine::{CloudStore, InMemoryCloud, SyncEngine, SyncReport};
