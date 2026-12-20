use super::*;
use crate::app_state::tests::test_state;
use std::fs;

fn fixture() -> (SqliteProjectStore, CanvasTarget) {
    let doc = crate::seed::seed_document().0;
    let (store, manifest) = SqliteProjectStore::create_folder(
        &std::env::temp_dir(),
        &format!("graphite-home-{}", ProjectId::new()),
    )
    .unwrap();
    store.create_folder_in(Path::new("草稿")).unwrap();
    store
        .add_named_canvas(manifest.id, &doc, Path::new("草稿/Scene.graphite"))
        .unwrap();
    let project = RecentProjectRef {
        id: manifest.id.to_string(),
        path: store.folder_root().unwrap().to_string_lossy().into_owned(),
        name: manifest.name,
        last_opened: 42,
        favorite: true,
        canvases: 9,
    };
    let (id, path) = store.canvas_files(manifest.id).unwrap().pop().unwrap();
    (
        store,
        CanvasTarget {
            project: Rc::new(project),
            id,
            path,
        },
    )
}

#[test]
fn nested_search_copy_rename_trash_and_recent_counts() {
    let (store, mut target) = fixture();
    let mut recent = [(*target.project).clone()];
    let list = HomeCanvases::load(&target.project);
    assert!(list.update_count(&mut recent));
    assert_eq!(recent[0].canvases, 1);
    assert_eq!(recent[0].last_opened, 42);
    assert!(recent[0].favorite);
    assert!(view::matches_query(&list.files[0].1, "scene"));
    assert!(view::matches_query(&list.files[0].1, "草稿/sc"));
    assert!(!view::matches_query(&list.files[0].1, "scene2"));

    let name = list.initial_name(&target, Edit::Copy);
    target.apply(Edit::Copy, &name).unwrap();
    let list = HomeCanvases::load(&target.project);
    assert!(list.update_count(&mut recent));
    assert_eq!(recent[0].canvases, 2);
    assert_ne!(list.initial_name(&target, Edit::Copy), name);
    let (copy_id, copy_path) = list.files.iter().find(|(id, _)| *id != target.id).unwrap();
    assert_eq!(copy_path.parent(), target.path.parent());
    assert!(target.apply(Edit::Rename, &name).is_err());
    target.apply(Edit::Rename, "新名字.graphite").unwrap();
    assert!(target.apply(Edit::Trash, "").is_err());
    target.path = target.path.with_file_name("新名字.graphite");
    target.apply(Edit::Trash, "").unwrap();
    let trash = store.folder_root().unwrap().join(".graphite/trash");
    let saved = fs::read_dir(trash)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join(&target.path);
    assert_eq!(
        SqliteProjectStore::read_canvas_file(&saved).unwrap().id,
        target.id
    );

    target.id = *copy_id;
    target.path = copy_path.clone();
    target.apply(Edit::Trash, "").unwrap();
    let empty = HomeCanvases::load(&target.project);
    assert!(empty.update_count(&mut recent));
    assert_eq!(recent[0].canvases, 0);
    assert!(empty.files.is_empty());
    assert!(empty.error.is_none());
}

#[test]
fn rejects_stale_ids_paths_and_invalid_destinations() {
    let (_store, target) = fixture();
    for invalid in ["../x", "a\\b", "bad:name", ".graphite", ""] {
        assert!(target.apply(Edit::Copy, invalid).is_err());
        assert!(target.apply(Edit::Rename, invalid).is_err());
    }
    let mut stale = target.clone();
    stale.id = DocumentId::new();
    assert!(stale.apply(Edit::Trash, "").is_err());
    stale = target.clone();
    stale.path = PathBuf::from("../Scene.graphite");
    assert!(stale.open().is_err());
    stale = target.clone();
    Rc::make_mut(&mut stale.project).id = ProjectId::new().to_string();
    let failed = HomeCanvases::load(&stale.project);
    assert!(failed.error.is_some());
    assert!(!failed.update_count(&mut [(*stale.project).clone()]));
    assert!(stale.apply(Edit::Trash, "").is_err());
    Rc::make_mut(&mut stale.project).path = "relative".into();
    assert!(stale.open().is_err());
    assert!(target.open().is_ok());
}

#[test]
fn requested_canvas_overrides_restored_tab_and_failure_keeps_dirty_source() {
    let (store, target) = fixture();
    let other = crate::seed::seed_document().0;
    let id = ProjectId::parse(&target.project.id).unwrap();
    store
        .add_named_canvas(id, &other, Path::new("Other.graphite"))
        .unwrap();
    store.save_workspace(&serde_json::json!({"tabs":[{"id":other.id.to_string()}],"active":other.id.to_string()}).to_string()).unwrap();
    let mut state = test_state();
    for restore in [true, false] {
        let (opened, manifest) = target.open().unwrap();
        state
            .attach_folder_at(opened, manifest, restore, Some((target.id, &target.path)))
            .unwrap();
        assert_eq!(state.engine.document().id, target.id);
        assert_eq!(state.catalog.selected, target.path);
        assert_eq!(state.tabs.len(), if restore { 2 } else { 1 });
    }
    state.dirty = true;
    let (opened, manifest) = target.open().unwrap();
    let file = store
        .folder_root()
        .unwrap()
        .join(pg_storage::CANVAS_DIR)
        .join("Other.graphite");
    fs::write(file, b"broken").unwrap();
    assert!(
        state
            .attach_folder_at(
                opened,
                manifest,
                false,
                Some((other.id, Path::new("Other.graphite")))
            )
            .is_err()
    );
    assert!(state.dirty);
    assert_eq!(state.engine.document().id, target.id);
}
