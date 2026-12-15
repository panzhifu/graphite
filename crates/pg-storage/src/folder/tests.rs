use super::*;
use crate::AutosaveStore;
use pg_model::DocumentId;

fn temp() -> PathBuf {
    let path = std::env::temp_dir().join(format!("graphite-folder-{}", ProjectId::new()));
    fs::create_dir(&path).unwrap();
    path
}

#[test]
fn no_false_save() {
    let parent = temp();
    let store =
        SqliteProjectStore::open(parent.join("global.db"), parent.join("projects")).unwrap();
    let m = store.create("New").unwrap();
    let doc = Document::new(DocumentId::new());
    assert!(store.save_canvas(m.id, &doc).is_err());
    assert!(!store.canvas_path(m.id, doc.id).exists());
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn project_relocation_rebuilds_metadata_and_keeps_workspace() {
    let parent = temp();
    let mut doc = Document::new(DocumentId::new());
    let asset = doc.assets_mut().put("image/png", b"png payload");
    let (store, m) = SqliteProjectStore::create_folder_with_canvas(
        &parent,
        "测试项目",
        &doc,
        Path::new("主画布.graphite"),
    )
    .unwrap();
    let root = parent.join("测试项目");
    assert_eq!(store.folder_root().unwrap(), root);
    assert_eq!(m.canvas_ids, [doc.id]);
    assert!(root.join("project.json").is_file());
    assert!(root.join("canvases/主画布.graphite").is_file());
    assert!(root.join(".graphite/project.db").is_file());
    let chapter = Path::new("第一章");
    store.create_folder_in(chapter).unwrap();
    store.create_folder_in(Path::new("第一章/分镜")).unwrap();
    let second = Document::new(DocumentId::new());
    store
        .add_named_canvas(m.id, &second, Path::new("第一章/分镜/场景.graphite"))
        .unwrap();
    store.move_entry(chapter, Path::new("第二章")).unwrap();
    let renamed = Path::new("第二章/分镜/序幕.graphite");
    store
        .move_entry(Path::new("第二章/分镜/场景.graphite"), renamed)
        .unwrap();
    assert_eq!(
        store.canvas_files(m.id).unwrap()[1],
        (second.id, renamed.to_path_buf())
    );
    store.save_canvas(m.id, &second).unwrap();
    assert_eq!(store.load_canvas(m.id, second.id).unwrap().id, second.id);
    store.rename_project("星海").unwrap();
    store.save_workspace(r#"{"width":234}"#).unwrap();
    drop(store);
    fs::remove_file(root.join(".graphite/project.db")).unwrap();
    let moved = parent.join("MOVED");
    fs::rename(root, &moved).unwrap();
    let (store, reloaded) = SqliteProjectStore::open_folder(&moved).unwrap();
    assert_eq!(reloaded.id, m.id);
    assert_eq!(reloaded.name, "星海");
    assert_eq!(reloaded.canvas_ids, [doc.id, second.id]);
    assert_eq!(store.load_workspace().unwrap().unwrap(), r#"{"width":234}"#);
    assert_eq!(store.get_asset(m.id, &asset).unwrap(), b"png payload");
    assert_eq!(
        store.list_assets(m.id).unwrap()[0].canvas_ids,
        [doc.id.to_string()]
    );
    assert_eq!(
        store
            .load_canvas(m.id, doc.id)
            .unwrap()
            .assets()
            .get(&asset)
            .unwrap(),
        b"png payload"
    );
    store.trash_entry(Path::new("第二章")).unwrap();
    assert_eq!(store.open_project(m.id).unwrap().canvas_ids, [doc.id]);
    assert!(store.save_canvas(m.id, &second).is_err());
    assert!(
        fs::read_dir(moved.join(".graphite/trash"))
            .unwrap()
            .any(|e| e.unwrap().path().join(renamed).exists())
    );
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn conflicting_paths_never_overwrite_and_failed_creation_rolls_back() {
    let parent = temp();
    let doc = Document::new(DocumentId::new());
    for bad in ["..", "CON", "bad:name", "x/y", "a\\b", "end.", "x "] {
        assert!(SqliteProjectStore::create_folder(&parent, bad).is_err());
    }
    assert!(
        SqliteProjectStore::create_folder_with_canvas(
            &parent,
            "bad",
            &doc,
            Path::new("../escape.graphite")
        )
        .is_err()
    );
    assert!(!parent.join("bad").exists());
    let (store, m) = SqliteProjectStore::create_folder(&parent, "demo").unwrap();
    assert!(SqliteProjectStore::create_folder(&parent, "demo").is_err());
    assert!(store.create_folder_in(Path::new("../other")).is_err());
    assert!(store.create_folder_in(&parent).is_err());
    assert!(store.move_entry(Path::new(""), Path::new("sub")).is_err());
    assert!(store.trash_entry(Path::new(".")).is_err());
    let path = Path::new("main.graphite");
    store.add_named_canvas(m.id, &doc, path).unwrap();
    let other = Document::new(DocumentId::new());
    assert!(store.add_named_canvas(m.id, &other, path).is_err());
    assert!(
        store
            .add_named_canvas(m.id, &doc, Path::new("duplicate.graphite"))
            .is_err()
    );
    assert!(
        store
            .add_named_canvas(ProjectId::new(), &other, Path::new("other.graphite"))
            .is_err()
    );
    let source = Path::new("other.graphite");
    store.add_named_canvas(m.id, &other, source).unwrap();
    assert!(store.move_entry(source, path).is_err());
    assert!(
        store
            .move_entry(source, Path::new("../escape.graphite"))
            .is_err()
    );
    assert!(store.move_entry(source, Path::new("other.txt")).is_err());
    assert_eq!(store.load_canvas(m.id, doc.id).unwrap().id, doc.id);
    let root = parent.join("demo");
    let first = root.join("canvases/main.graphite");
    let recovery = AutosaveStore::new(root.join(".graphite/recovery"));
    recovery.save_recovery(m.id, doc.id, &doc).unwrap();
    fs::write(&first, other.to_binary().unwrap()).unwrap();
    assert!(store.save_canvas(m.id, &doc).is_err());
    assert_eq!(
        SqliteProjectStore::read_canvas_file(&first).unwrap().id,
        other.id
    );
    assert!(store.refresh_folder().is_err());
    assert_eq!(recovery.load_recovery(m.id, doc.id).unwrap().id, doc.id);
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn import_copy_uses_new_ids_and_keeps_embedded_resources() {
    let parent = temp();
    let mut source = Document::new(DocumentId::new());
    let video = source.assets_mut().put("video/mp4", b"video");
    let (origin, _) = SqliteProjectStore::create_folder_with_canvas(
        &parent,
        "A",
        &source,
        Path::new("主.graphite"),
    )
    .unwrap();
    let (target, m) = SqliteProjectStore::create_folder(&parent, "B").unwrap();
    let doc = SqliteProjectStore::read_canvas_file(&parent.join("A/canvases/主.graphite")).unwrap();
    let copy = target
        .copy_canvas_as(m.id, &doc, Path::new("导入.graphite"))
        .unwrap();
    assert_ne!(copy.id, source.id);
    assert_eq!(copy.assets().get(&video), Some(b"video".as_slice()));
    assert_eq!(target.get_asset(m.id, &video).unwrap(), b"video");
    assert_eq!(
        target.list_assets(m.id).unwrap()[0].canvas_ids,
        [copy.id.to_string()]
    );
    assert!(parent.join("B/assets/videos").join(&video.hash).exists());
    drop(origin);
    drop(target);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn corrupt_index_is_archived_and_rebuilt() {
    let parent = temp();
    let doc = Document::new(DocumentId::new());
    let (store, m) = SqliteProjectStore::create_folder_with_canvas(
        &parent,
        "demo",
        &doc,
        Path::new("main.graphite"),
    )
    .unwrap();
    drop(store);
    let root = parent.join("demo");
    fs::write(root.join(".graphite/project.db"), b"not a real database").unwrap();
    let (store, reloaded) = SqliteProjectStore::open_folder(&root).unwrap();
    assert_eq!(reloaded.id, m.id);
    assert_eq!(store.load_canvas(m.id, doc.id).unwrap().id, doc.id);
    assert!(
        fs::read_dir(root.join(".graphite")).unwrap().any(|e| e
            .unwrap()
            .path()
            .join("project.db")
            .exists())
    );
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn empty_folders_trash_and_exports() {
    let parent = temp();
    let (store, _) = SqliteProjectStore::create_folder(&parent, "demo").unwrap();
    store.create_folder_in(Path::new("空目录")).unwrap();
    assert_eq!(store.folders().unwrap(), [Path::new("空目录")]);
    store.trash_entry(Path::new("空目录")).unwrap();
    assert!(store.folders().unwrap().is_empty());
    let root = store.folder_root().unwrap();
    assert!(
        fs::read_dir(root.join(".graphite/trash"))
            .unwrap()
            .any(|e| e.unwrap().path().join("空目录").is_dir())
    );
    fs::create_dir(root.join("exports/test")).unwrap();
    fs::write(root.join("exports/test/out.png"), b"png").unwrap();
    assert_eq!(store.scan_exports().unwrap(), [Path::new("test/out.png")]);
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[cfg(unix)]
#[test]
fn links_cannot_escape_the_project() {
    let parent = temp();
    let (store, m) = SqliteProjectStore::create_folder(&parent, "demo").unwrap();
    std::os::unix::fs::symlink(&parent, parent.join("demo/canvases/link")).unwrap();
    assert!(
        store
            .add_named_canvas(
                m.id,
                &Document::new(DocumentId::new()),
                Path::new("link/escape.graphite")
            )
            .is_err()
    );
    assert!(!parent.join("escape.graphite").exists());
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn rebuild_after_table_loss_and_recover_external_move() {
    let parent = temp();
    let doc = Document::new(DocumentId::new());
    let (store, m) = SqliteProjectStore::create_folder_with_canvas(
        &parent,
        "demo",
        &doc,
        Path::new("A.graphite"),
    )
    .unwrap();
    let root = parent.join("demo");
    store
        .connection()
        .execute("DROP TABLE canvas_assets", [])
        .unwrap();
    drop(store);
    let (store, _) = SqliteProjectStore::open_folder(&root).unwrap();
    fs::rename(
        root.join("canvases/A.graphite"),
        root.join("canvases/B.graphite"),
    )
    .unwrap();
    assert!(store.save_canvas(m.id, &doc).is_err());
    store.refresh_folder().unwrap();
    assert_eq!(
        store.canvas_files(m.id).unwrap()[0].1,
        Path::new("B.graphite")
    );
    store.save_canvas(m.id, &doc).unwrap();
    let mut wrong = read_manifest(&root).unwrap();
    wrong.id = ProjectId::new();
    fs::write(root.join(MANIFEST_FILE), wrong.to_json().unwrap()).unwrap();
    assert!(store.save_canvas(m.id, &doc).is_err());
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn imported_assets_are_portable_and_tampered_content_is_detected() {
    let parent = temp();
    let path = parent.join("picture.PNG");
    fs::write(&path, b"sample-image").unwrap();
    let (store, m) = SqliteProjectStore::create_folder(&parent, "demo").unwrap();
    let reference = store.import_asset(m.id, &path).unwrap();
    assert_eq!(reference.mime, "image/png");
    drop(store);
    let root = parent.join("demo");
    fs::remove_file(root.join(".graphite/project.db")).unwrap();
    let (store, _) = SqliteProjectStore::open_folder(&root).unwrap();
    assert_eq!(store.list_assets(m.id).unwrap().len(), 1);
    assert_eq!(store.get_asset(m.id, &reference).unwrap(), b"sample-image");
    fs::write(
        root.join("assets/images").join(&reference.hash),
        b"bad data",
    )
    .unwrap();
    assert!(store.get_asset(m.id, &reference).is_err());
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn index_paths_cannot_escape_project_and_refresh_repairs_them() {
    let parent = temp();
    let doc = Document::new(DocumentId::new());
    let (store, m) = SqliteProjectStore::create_folder_with_canvas(
        &parent,
        "demo",
        &doc,
        Path::new("A.graphite"),
    )
    .unwrap();
    store
        .connection()
        .execute(
            "UPDATE canvases SET relative_path='canvases/../../outside.graphite'",
            [],
        )
        .unwrap();
    assert!(store.load_canvas(m.id, doc.id).is_err());
    assert!(store.save_canvas(m.id, &doc).is_err());
    assert!(!parent.join("outside.graphite").exists());
    store.refresh_folder().unwrap();
    assert_eq!(store.load_canvas(m.id, doc.id).unwrap().id, doc.id);
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}
