use crate::app_state::{AppState, tests::test_state};
use pg_config::{ConfigStore, FileConfigStore};
use pg_model::{DocumentId, Point2D};
use pg_storage::CanvasFile;
use std::{fs, path::PathBuf};

fn temporary() -> PathBuf {
    let root = std::env::temp_dir().join(DocumentId::new().to_string());
    fs::create_dir(&root).unwrap();
    root
}

#[test]
fn invalid_database_keeps_original_and_editor_alive() {
    let root = temporary();
    let db = root.join("graphite.db");
    fs::write(&db, b"invalid database SENSITIVE").unwrap();
    let mut s = AppState::new_with_config_dir(&root);
    assert!(s.projects().is_err());
    assert!(s.create_project("unavailable").is_err());
    s.create_default_shape_at(Point2D::ORIGIN);
    assert!(s.try_save_tab(0).is_err() && s.dirty);
    let mut doc = crate::seed::seed_document().0;
    let asset = doc.assets_mut().put("image/png", b"synthetic media");
    let src = root.join("source.graphite");
    CanvasFile::save_as(&src, &doc).unwrap();
    let original = fs::read(&src).unwrap();
    s.open_file(CanvasFile::open(&src).unwrap()).unwrap();
    assert_eq!(s.dirty_tabs(), [0]);
    assert!(!s.show_welcome && s.project_id.is_none());
    s.create_default_shape_at(Point2D::ORIGIN);
    let dst = root.join("new.GRAPHITE");
    s.save_file_as(doc.id, &dst).unwrap();
    s.create_default_shape_at(Point2D::from_f64(400., 0.));
    s.try_save_tab(1).unwrap();
    let (saved, _) = CanvasFile::open(&dst).unwrap();
    assert_eq!(saved.nodes().len(), 2);
    assert!(saved.assets().contains(&asset.hash));
    assert_eq!(s.dirty_tabs(), [0]);
    assert_eq!(fs::read(src).unwrap(), original);
    assert_eq!(fs::read(db).unwrap(), b"invalid database SENSITIVE");
    assert!(s.recovery_store().is_none());
}

#[test]
fn duplicate_identity_stale_picker_and_retry_keep_the_original_target() {
    let root = temporary();
    let mut s = test_state();
    let src = root.join("original.graphite");
    let alt = root.join("copy.graphite");
    let doc = crate::seed::seed_document().0;
    CanvasFile::save_as(&src, &doc).unwrap();
    fs::copy(&src, &alt).unwrap();
    s.open_file(CanvasFile::open(&src).unwrap()).unwrap();
    s.create_default_shape_at(Point2D::ORIGIN);
    assert!(s.open_file(CanvasFile::open(&alt).unwrap()).is_err());
    assert!(s.open_file(CanvasFile::open(&src).unwrap()).is_err());
    assert!(s.save_file_as(doc.id, &alt).is_err());
    assert_eq!(s.dirty_tabs(), [0]);
    let old = fs::read(&src).unwrap();
    let mut newer = doc.clone();
    newer.assets_mut().put("image/png", b"external change");
    let changed = newer.to_binary().unwrap();
    fs::write(&src, &changed).unwrap();
    assert!(s.try_save_tab(0).is_err());
    s.close_tab(0);
    s.open_scratch_canvas();
    let dest = root.join("late.graphite");
    assert!(s.save_file_as(doc.id, &dest).is_err());
    assert!(!dest.exists());
    assert!(s.resolve_tabs(&[0], true).is_err());
    assert_eq!(s.dirty_tabs(), [0]);
    assert_eq!(fs::read(&src).unwrap(), changed);
    fs::write(&src, &old).unwrap();
    s.try_save_tab(0).unwrap();
    assert_eq!(CanvasFile::open(&src).unwrap().0.nodes().len(), 1);
    assert_eq!(fs::read(alt).unwrap(), old);
    assert!(s.dirty_tabs().is_empty());
}

#[test]
fn project_save_as_is_independent_and_not_restored_as_a_project_tab() {
    let mut s = test_state();
    s.create_project("mixed").unwrap();
    let id = s.engine.document().id;
    let root = s.projects().unwrap().folder_root().unwrap().to_owned();
    let managed = root.join(pg_storage::CANVAS_DIR);
    let source = managed.join(&s.catalog.files[&id]);
    let before = fs::read(&source).unwrap();
    s.create_default_shape_at(Point2D::ORIGIN);
    assert!(s.open_file(CanvasFile::open(&source).unwrap()).is_err());
    assert!(s.save_file_as(id, &managed.join("alias.graphite")).is_err());
    let external = temporary().join("standalone.graphite");
    s.save_file_as(id, &external).unwrap();
    let copy = s.engine.document().id;
    assert_ne!(copy, id);
    assert_eq!(s.dirty_tabs(), [0]);
    s.create_default_shape_at(Point2D::from_f64(400., 0.));
    s.try_save_tab(1).unwrap();
    assert_eq!(fs::read(source).unwrap(), before);
    assert_eq!(CanvasFile::open(&external).unwrap().0.nodes().len(), 2);
    s.persist_workspace().unwrap();
    let raw = s.projects().unwrap().load_workspace().unwrap().unwrap();
    assert!(!raw.contains(&copy.to_string()) && raw.contains(&id.to_string()));
    s.close_tab(1);
    assert!(s.catalog.standalone.is_empty());
    assert_eq!(s.engine.document().id, id);
    assert!(s.dirty);
}

#[test]
fn commit_failure_retries_only_the_published_version_and_keeps_new_edits() {
    let mut s = test_state();
    s.create_project("repair").unwrap();
    let id = s.engine.document().id;
    let store = s.projects().unwrap();
    let path = store
        .folder_root()
        .unwrap()
        .join(pg_storage::CANVAS_DIR)
        .join(&s.catalog.files[&id]);
    let db = pg_storage::open_sqlite(store.db_path()).unwrap();
    db.execute_batch("CREATE TABLE fail_commit(project TEXT REFERENCES projects(id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER fail_save AFTER UPDATE ON canvases BEGIN INSERT INTO fail_commit VALUES ('missing'); END;").unwrap();
    s.create_default_shape_at(Point2D::ORIGIN);
    s.engine.put_asset("image/png", b"embedded");
    let published = s.engine.to_binary().unwrap();
    assert_eq!(
        s.try_save_tab(0).unwrap_err().fields["effect"],
        "file_replaced"
    );
    assert!(s.dirty && s.catalog.repairs.contains_key(&id));
    assert!(s.repair_index(id).is_err());
    assert!(s.resolve_tabs(&[0], false).is_err());
    s.close_tab(0);
    s.create_default_shape_at(Point2D::from_f64(400., 0.));
    let latest = s.engine.to_binary().unwrap();
    assert_ne!(published, latest);
    db.execute_batch("DROP TRIGGER fail_save").unwrap();
    assert!(s.try_save_tab(0).is_err());
    assert_eq!(fs::read(&path).unwrap(), published);
    fs::write(&path, &latest).unwrap();
    assert!(s.repair_index(id).is_err());
    assert_eq!(fs::read(&path).unwrap(), latest);
    fs::write(&path, &published).unwrap();
    s.repair_index(id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), published);
    assert!(s.dirty && s.catalog.repairs.is_empty());
    assert_eq!(s.catalog.assets.len(), 1);
    s.try_save_tab(0).unwrap();
    assert_eq!(fs::read(path).unwrap(), latest);
    assert!(!s.dirty);
}

#[test]
fn startup_fallback_preserves_bad_settings_and_has_no_sensitive_subject() {
    let root = temporary();
    let store = FileConfigStore::new(&root);
    fs::write(store.path(), b"SENSITIVE invalid").unwrap();
    let (config, failed) = crate::load_settings(&store);
    assert!(failed && store.save(&config).is_err());
    assert_eq!(fs::read(store.path()).unwrap(), b"SENSITIVE invalid");
    assert!(crate::startup_notice(false, false, false).is_none());
    for flags in [
        (false, true, false),
        (true, false, false),
        (false, false, true),
        (true, true, true),
    ] {
        let msg = crate::startup_notice(flags.0, flags.1, flags.2).unwrap();
        assert!(!msg.contains("SENSITIVE") && !msg.contains(&root.to_string_lossy().to_string()));
    }
}

#[test]
fn unavailable_log_directory_keeps_the_original_file() {
    const CHILD: &str = "GRAPHITE_LOG_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store_ui_tests::unavailable_log_directory_keeps_the_original_file",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed")
        );
        assert!(!String::from_utf8_lossy(&output.stderr).contains("SENSITIVE"));
        return;
    }
    let path = temporary().join("SENSITIVE");
    fs::write(&path, b"original").unwrap();
    let mut cfg = pg_config::AppConfig::default();
    cfg.log.directory = path.to_string_lossy().into_owned();
    assert!(!crate::start_logging(&cfg));
    assert_eq!(fs::read(path).unwrap(), b"original");
}

#[test]
fn standalone_map_reopens_with_folds_content_and_opaque_bytes() {
    use crate::mindmap::{self, BRANCH_COLLAPSED, Direction};
    use graphite_notes::{COMPOSITE_KIND, NOTE_TITLE, SIMPLE_NOTE_KIND, title};
    use pg_model::{NodeContent, ResolvedCommand as Cmd};
    let path = temporary().join("map.graphite");
    let mut s = test_state();
    s.open_scratch_canvas();
    let root = s.create_kind_at(SIMPLE_NOTE_KIND, Point2D::ORIGIN);
    s.set_node_text(root, "根主题");
    let child = s.create_child_node(root, COMPOSITE_KIND).unwrap();
    assert!(s.undo());
    assert!(!s.engine.nodes().contains(child));
    assert!(s.redo());
    assert_eq!(mindmap::parent(&s.engine, child), Some(root));
    s.set_node_text(child, "子主题");
    let future = s.create_kind_at(SIMPLE_NOTE_KIND, Point2D::from_f64(-800., 0.));
    let data = NodeContent::new(77, vec![0xff, 0, 42, 0xfe]);
    s.submit_payload(Cmd::SetNodeContent {
        id: future,
        content: data.clone(),
        expected_version: s.engine.version_of(future),
    });
    let fold = |enabled| Cmd::SetNodeFlag {
        id: root,
        flag: BRANCH_COLLAPSED.bits(),
        enabled,
    };
    s.submit_payload(fold(true));
    s.save_file_as(s.engine.document().id, &path).unwrap();
    let mut opened = test_state();
    opened.open_file(CanvasFile::open(&path).unwrap()).unwrap();
    assert!(opened.read_only(future));
    assert!(opened.create_child_node(future, SIMPLE_NOTE_KIND).is_none());
    opened.set_node_text(future, "blocked");
    assert_eq!(opened.engine.nodes().get(future).unwrap().content, data);
    assert_eq!(mindmap::branch_collapsed(&opened.engine, root), Some(true));
    assert!(!opened.engine.is_node_visible(child));
    for (id, expected) in [(root, "根主题"), (child, "子主题")] {
        let node = opened.engine.nodes().get(id).unwrap();
        assert_eq!(title(node).as_deref(), Some(expected));
        assert!(node.attributes.get(NOTE_TITLE).is_none());
        assert!(opened.engine.text_buffer(id).is_none());
    }
    opened.submit_payload(fold(false));
    assert_eq!(
        mindmap::navigate(&opened.engine, root, Direction::Right),
        Some(child)
    );
    assert!(opened.undo());
    assert!(!opened.engine.is_node_visible(child));
    assert!(opened.redo());
    assert!(opened.engine.is_node_visible(child));
    opened.try_save_tab(opened.active_tab).unwrap();
    assert_eq!(
        CanvasFile::open(&path)
            .unwrap()
            .0
            .nodes()
            .get(future)
            .unwrap()
            .content,
        data
    );
}
