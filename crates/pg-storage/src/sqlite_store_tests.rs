#![cfg(test)]

use super::*;
use crate::sync_engine::SyncCursorDirection;
use pg_model::ActorId;

fn temp_store(name: &str) -> (SqliteProjectStore, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "graphite-sqlite-{}-{}-{name}",
        std::process::id(),
        ProjectId::new()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = SqliteProjectStore::open(root.join("graphite.db"), root.join("projects")).unwrap();
    (store, root)
}

#[test]
fn project_canvas_and_asset_round_trip() {
    let (store, root) = temp_store("roundtrip");
    let project = store.create("漫剧").unwrap();
    assert!(store.list().unwrap().iter().any(|p| p.id == project.id));

    let mut doc = Document::new(DocumentId::new());
    doc.set_local_actor(ActorId::from_u128(1));
    let manifest = store.add_canvas(project.id, &doc).unwrap();
    assert_eq!(manifest.canvas_ids.len(), 1);
    let loaded = store.load_canvas(project.id, doc.id).unwrap();
    assert_eq!(loaded.id, doc.id);
    store.save_canvas(project.id, &loaded).unwrap();

    let reference = store.put_asset(project.id, "image/png", b"abc").unwrap();
    assert_eq!(store.get_asset(project.id, &reference).unwrap(), b"abc");
    let duplicate = store.put_asset(project.id, "image/png", b"abc").unwrap();
    assert_eq!(duplicate.hash, reference.hash);
    assert_eq!(duplicate.mime, reference.mime);
    let asset_rows: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE hash = ?1",
            [&reference.hash],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(asset_rows, 1);

    let actor = ActorId::from_u128(7);
    let cursor = SyncCursor { lamport: 42, actor };
    assert_eq!(
        store
            .sync_cursor(project.id, doc.id, SyncCursorDirection::Pull)
            .unwrap(),
        None
    );
    store
        .set_sync_cursor(project.id, doc.id, SyncCursorDirection::Pull, cursor)
        .unwrap();
    store
        .set_sync_cursor(project.id, doc.id, SyncCursorDirection::Push, cursor)
        .unwrap();
    assert_eq!(
        store
            .sync_cursor(project.id, doc.id, SyncCursorDirection::Pull)
            .unwrap(),
        Some(cursor)
    );

    let reopened =
        SqliteProjectStore::open(root.join("graphite.db"), root.join("projects")).unwrap();
    assert_eq!(
        reopened
            .sync_cursor(project.id, doc.id, SyncCursorDirection::Pull)
            .unwrap(),
        Some(cursor)
    );
    assert_eq!(
        reopened
            .sync_cursor(project.id, doc.id, SyncCursorDirection::Push)
            .unwrap(),
        Some(cursor)
    );
    let newer = SyncCursor { lamport: 43, actor };
    reopened
        .set_sync_cursor(project.id, doc.id, SyncCursorDirection::Pull, newer)
        .unwrap();
    assert_eq!(
        reopened
            .sync_cursor(project.id, doc.id, SyncCursorDirection::Pull)
            .unwrap(),
        Some(newer)
    );

    let manifest = store.remove_canvas(project.id, doc.id).unwrap();
    assert!(manifest.canvas_ids.is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn asset_library_lists_records_and_reports_orphans() {
    let (store, root) = temp_store("assets");
    let project = store.create("资源测试").unwrap();
    let mut doc = Document::new(DocumentId::new());
    doc.set_local_actor(ActorId::from_u128(1));
    let manifest = store.add_canvas(project.id, &doc).unwrap();
    let canvas = manifest.canvas_ids[0];

    let video = store.put_asset(project.id, "video/mp4", b"video").unwrap();
    let audio = store.put_asset(project.id, "audio/mpeg", b"audio").unwrap();
    store
        .record_canvas_assets(project.id, canvas, std::slice::from_ref(&video.hash))
        .unwrap();

    let entries = store.list_assets(project.id).unwrap();
    assert_eq!(entries.len(), 2);
    let video_entry = entries.iter().find(|e| e.hash == video.hash).unwrap();
    assert_eq!(video_entry.canvas_ids, vec![canvas.to_string()]);
    let audio_entry = entries.iter().find(|e| e.hash == audio.hash).unwrap();
    assert!(audio_entry.canvas_ids.is_empty());

    // Assets are linked to the project, so none are orphans yet.
    assert!(store.orphan_assets().unwrap().is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn directory_import_and_export_round_trip() {
    let root = std::env::temp_dir().join(format!(
        "graphite-sqlite-import-{}-{}",
        std::process::id(),
        ProjectId::new()
    ));
    let _ = fs::remove_dir_all(&root);
    let dir_root = root.join("directory");
    let mut dir_store = crate::ProjectStore::new(&dir_root);
    let project = dir_store.create("导入测试").unwrap();
    let mut doc = Document::new(DocumentId::new());
    doc.set_local_actor(ActorId::from_u128(1));
    dir_store.add_canvas(project.id, &doc).unwrap();

    let sqlite = SqliteProjectStore::open(root.join("graphite.db"), root.join("projects")).unwrap();
    let imported = sqlite
        .import_directory_project(&dir_store, project.id)
        .unwrap();
    assert_eq!(imported.name, "导入测试");
    assert_eq!(sqlite.load_canvas(project.id, doc.id).unwrap().id, doc.id);

    let export_root = root.join("export");
    let mut export_store = crate::ProjectStore::new(&export_root);
    sqlite
        .export_directory_project(project.id, &mut export_store)
        .unwrap();
    assert_eq!(export_store.open(project.id).unwrap().canvas_ids.len(), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn add_canvas_rolls_back_metadata_when_file_write_fails() {
    let (store, root) = temp_store("rollback");
    let project = store.create("回滚测试").unwrap();
    let document = Document::new(DocumentId::new());
    let canvas_path = store.canvas_path(project.id, document.id);
    fs::create_dir_all(canvas_path.parent().unwrap()).unwrap();
    fs::create_dir_all(&canvas_path).unwrap();

    assert!(store.add_canvas(project.id, &document).is_err());
    let count: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM canvases WHERE project_id = ?1 AND canvas_id = ?2",
            params![project.id.to_string(), document.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    assert!(
        store
            .read_manifest(project.id)
            .unwrap()
            .canvas_ids
            .is_empty()
    );
    let _ = fs::remove_dir_all(root);
}
