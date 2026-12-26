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
fn same_id_external_change_after_project_load_is_not_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let doc = Document::new(DocumentId::new());
    let (store, m) = SqliteProjectStore::create_folder_with_canvas(
        root.path(),
        "sample",
        &doc,
        Path::new("canvas.graphite"),
    )
    .unwrap();
    let mut loaded = store.load_canvas(m.id, doc.id).unwrap();
    let mut external = loaded.clone();
    loaded.assets_mut().put("image/png", b"local");
    external.assets_mut().put("image/png", b"other");
    let path = root.path().join("sample/canvases/canvas.graphite");
    fs::write(&path, external.to_binary().unwrap()).unwrap();
    let err = store.save_canvas(m.id, &loaded).unwrap_err();
    assert_eq!(err.code, pg_error::ErrorCode::StaleData);
    assert_eq!(err.fields["effect"], "file_unchanged");
    assert_eq!(fs::read(&path).unwrap(), external.to_binary().unwrap());
    let reloaded = store.load_canvas(m.id, doc.id).unwrap();
    store.save_canvas(m.id, &reloaded).unwrap();
}

#[test]
fn failed_index_update_preserves_original_canvas() {
    let (store, root) = temp_store("before-replace");
    let project = store.create("sample").unwrap().id;
    let mut doc = Document::new(DocumentId::new());
    store.add_canvas(project, &doc).unwrap();
    let original = doc.to_binary().unwrap();
    doc.assets_mut().put("image/png", b"new");
    store
        .connection()
        .execute_batch(
            "CREATE TRIGGER stop_save BEFORE UPDATE ON canvases
      BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
        )
        .unwrap();
    let err = store.save_canvas(project, &doc).unwrap_err();
    assert_eq!(err.fields["stage"], "index_update");
    assert_eq!(err.fields["effect"], "file_unchanged");
    assert_eq!(
        fs::read(store.canvas_path(project, doc.id)).unwrap(),
        original
    );
    drop(store);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_commit_keeps_published_file_and_repairs_only_verified_index() {
    let root = tempfile::tempdir().unwrap();
    let mut doc = Document::new(DocumentId::new());
    let (store, m) = SqliteProjectStore::create_folder_with_canvas(
        root.path(),
        "work",
        &doc,
        Path::new("sample.graphite"),
    )
    .unwrap();
    let path = root.path().join("work/canvases/sample.graphite");
    let original_size = fs::metadata(&path).unwrap().len() as i64;
    let indexed_size = || {
        store
            .connection()
            .query_row("SELECT byte_size FROM canvases", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let asset = doc.assets_mut().put("image/png", b"asset bytes");
    let bytes = doc.to_binary().unwrap();
    store.connection().execute_batch(
        "CREATE TABLE fail_commit(project TEXT REFERENCES projects(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER fail_save AFTER UPDATE ON canvases BEGIN
             INSERT INTO fail_commit VALUES ('missing');
         END;",
    ).unwrap();
    let err = store.save_canvas(m.id, &doc).unwrap_err();
    assert_eq!(err.fields["effect"], "file_replaced");
    assert_eq!(err.fields["stage"], "index_commit");
    assert_eq!(err.fields["retry"], "repair_index");
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(indexed_size(), original_size);
    assert!(store.repair_canvas_index(m.id, &doc).is_err());
    store
        .connection()
        .execute_batch("DROP TRIGGER fail_save")
        .unwrap();
    assert_eq!(
        store.clone().save_canvas(m.id, &doc).unwrap_err().fields["retry"],
        "repair_index"
    );
    let mut newer = doc.clone();
    newer.assets_mut().put("image/png", b"other");
    fs::write(&path, newer.to_binary().unwrap()).unwrap();
    assert_eq!(
        store.repair_canvas_index(m.id, &doc).unwrap_err().code,
        pg_error::ErrorCode::StaleData
    );
    assert_eq!(
        store.repair_canvas_index(m.id, &newer).unwrap_err().code,
        pg_error::ErrorCode::StaleData
    );
    assert_eq!(fs::read(&path).unwrap(), newer.to_binary().unwrap());
    assert_eq!(indexed_size(), original_size);
    fs::write(&path, &bytes).unwrap();
    let asset_path = root.path().join("work/assets/images").join(&asset.hash);
    fs::remove_file(&asset_path).unwrap();
    assert!(store.repair_canvas_index(m.id, &doc).is_err());
    assert!(!asset_path.exists());
    assert_eq!(indexed_size(), original_size);
    fs::write(&asset_path, b"asset bytes").unwrap();
    let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    for _ in 0..2 {
        store.repair_canvas_index(m.id, &doc).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), stamp);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(indexed_size(), bytes.len() as i64);
        assert_eq!(store.get_asset(m.id, &asset).unwrap(), b"asset bytes");
        assert_eq!(
            store.list_assets(m.id).unwrap()[0].canvas_ids,
            [doc.id.to_string()]
        );
    }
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
    let path = sqlite.canvas_path(project.id, doc.id);
    let mut future = doc.to_binary().unwrap();
    future[8] = 99;
    fs::write(&path, &future).unwrap();
    assert!(
        sqlite
            .import_directory_project(&dir_store, project.id)
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), future);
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

#[test]
fn strict_index_versions_block_load_save_and_repair() {
    let root = tempfile::tempdir().unwrap();
    let doc = Document::new(DocumentId::new());
    let (store, m) = SqliteProjectStore::create_folder_with_canvas(
        root.path(),
        "sample",
        &doc,
        Path::new("main.graphite"),
    )
    .unwrap();
    let path = root.path().join("sample/canvases/main.graphite");
    let bytes = fs::read(&path).unwrap();
    for (binary, format) in [(4, 2), (4, 4), (5, 2), (5, 3), (6, 4)] {
        store
            .connection()
            .execute(
                "UPDATE canvases SET binary_version=?1, snapshot_format_version=?2",
                params![binary, format],
            )
            .unwrap();
        assert!(store.load_canvas(m.id, doc.id).is_err());
        assert!(store.save_canvas(m.id, &doc).is_err());
        assert!(store.repair_canvas_index(m.id, &doc).is_err());
        assert!(store.refresh_folder().is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}
