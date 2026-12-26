use pg_error::ErrorCode;
use pg_model::{Document, DocumentId};
use pg_storage::CanvasFile;
use std::{
    fs,
    sync::{Arc, Barrier},
    thread,
};

#[test]
fn create_and_replace_protect_existing_unsupported_and_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("draft.graphite");
    let doc = Document::new(DocumentId::new());
    let mut file = CanvasFile::save_as(&path, &doc).unwrap();
    let other = Document::new(DocumentId::new());
    assert_eq!(file.save(&other).unwrap_err().code, ErrorCode::StaleData);
    let mut unknown = doc.to_binary().unwrap();
    unknown[8] = 99;
    let mut trailing = doc.to_binary().unwrap();
    trailing.extend_from_slice(b"unrecognized future data");
    for bytes in [unknown, trailing, b"corrupt".to_vec()] {
        fs::write(&path, &bytes).unwrap();
        assert!(CanvasFile::open(&path).is_err());
        assert_eq!(
            CanvasFile::save_as(&path, &doc).unwrap_err().code,
            ErrorCode::StaleData
        );
        assert_eq!(file.save(&doc).unwrap_err().code, ErrorCode::StaleData);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    fs::remove_file(&path).unwrap();
    assert_eq!(file.save(&doc).unwrap_err().code, ErrorCode::StaleData);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn simultaneous_same_id_edits_have_one_winner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.graphite");
    let doc = Document::new(DocumentId::new());
    let mut file = CanvasFile::save_as(&path, &doc).unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let writers = [1, 2].map(|value| {
        let (mut edit, mut target) = CanvasFile::open(&path).unwrap();
        let start = barrier.clone();
        thread::spawn(move || {
            edit.assets_mut().put("application/octet-stream", &[value]);
            start.wait();
            target.save(&edit).map(|()| edit.to_binary().unwrap())
        })
    });
    let results = writers.map(|writer| writer.join().unwrap());
    let (success, failures): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
    assert_eq!(success.len(), 1, "writer failures {failures:?}");
    assert_eq!(failures[0].as_ref().unwrap_err().code, ErrorCode::StaleData);
    assert_eq!(&fs::read(&path).unwrap(), success[0].as_ref().unwrap());
    assert_eq!(file.save(&doc).unwrap_err().code, ErrorCode::StaleData);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

fn invalid_snapshots(doc: &Document) -> Vec<Vec<u8>> {
    let bytes = doc.to_binary().unwrap();
    let mut inputs = vec![bytes[..bytes.len() - 1].to_vec()];
    for (container, format) in [(4, 2), (4, 3), (5, 2), (6, 3), (5, 4)] {
        let mut invalid = bytes.clone();
        invalid[8] = container;
        invalid[12] = format;
        inputs.push(invalid);
    }
    inputs
}

#[test]
fn strict_rejection_preserves_existing_files_and_recovery() {
    use pg_storage::{AutosaveStore, DocumentStore, FileSystemStore};
    let dir = tempfile::tempdir().unwrap();
    let doc = Document::new(DocumentId::new());
    let project = pg_model::ProjectId::new();
    let mut store = FileSystemStore::new(dir.path());
    let recovery = AutosaveStore::new(dir.path());
    let name = format!("{}.graphite", doc.id);
    let path = dir.path().join(&name);
    let backup = dir.path().join(project.to_string()).join(&name);
    let mut file = CanvasFile::save_as(&path, &doc).unwrap();
    recovery.save_recovery(project, doc.id, &doc).unwrap();
    for invalid in invalid_snapshots(&doc) {
        fs::write(&path, &invalid).unwrap();
        assert!(CanvasFile::open(&path).is_err());
        assert!(file.save(&doc).is_err());
        assert!(store.load(doc.id).is_err());
        assert!(store.save(&doc).is_err());
        assert!(store.delete(doc.id).is_err());
        assert_eq!(fs::read(&path).unwrap(), invalid);
        fs::write(&backup, doc.to_binary().unwrap()).unwrap();
        let pending = recovery.prepare(project, &doc).unwrap();
        fs::write(&backup, &invalid).unwrap();
        assert!(recovery.load_recovery(project, doc.id).is_err());
        assert!(pending.publish().is_err());
        assert!(recovery.save_recovery(project, doc.id, &doc).is_err());
        assert!(recovery.clear_recovery(project, doc.id).is_err());
        assert_eq!(fs::read(&backup).unwrap(), invalid);
    }
}

#[test]
fn strict_sqlite_import_export_and_save_preserve_invalid_sources_and_targets() {
    use pg_storage::{ProjectStore, SqliteProjectStore};
    let root = tempfile::tempdir().unwrap();
    let mut directory = ProjectStore::new(root.path().join("input"));
    let project = directory.create("sample").unwrap().id;
    let doc = Document::new(DocumentId::new());
    let mut first = Document::new(DocumentId::new());
    directory.add_canvas(project, &first).unwrap();
    directory.add_canvas(project, &doc).unwrap();
    let sqlite =
        SqliteProjectStore::open(root.path().join("index.db"), root.path().join("data")).unwrap();
    sqlite
        .import_directory_project(&directory, project)
        .unwrap();
    let first_original = first.to_binary().unwrap();
    first.assets_mut().put("image/png", b"new");
    directory.save_canvas(project, &first).unwrap();
    let first_name = format!("canvases/{}.graphite", first.id);
    let first_target = sqlite
        .projects_root()
        .join(project.to_string())
        .join(&first_name);
    let first_source = directory.project_dir(project).join(&first_name);
    let name = format!("canvases/{}.graphite", doc.id);
    let source = directory.project_dir(project).join(&name);
    let target = sqlite.projects_root().join(project.to_string()).join(&name);
    let original = doc.to_binary().unwrap();
    for invalid in invalid_snapshots(&doc) {
        fs::write(&source, &invalid).unwrap();
        assert!(
            sqlite
                .import_directory_project(&directory, project)
                .is_err()
        );
        assert!(
            sqlite
                .export_directory_project(project, &mut directory)
                .is_err()
        );
        assert_eq!(fs::read(&source).unwrap(), invalid);
        assert_eq!(fs::read(&target).unwrap(), original);
        fs::write(&source, &original).unwrap();
        fs::write(&target, &invalid).unwrap();
        assert!(sqlite.load_canvas(project, doc.id).is_err());
        assert!(sqlite.save_canvas(project, &doc).is_err());
        assert!(sqlite.remove_canvas(project, doc.id).is_err());
        assert!(
            sqlite
                .import_directory_project(&directory, project)
                .is_err()
        );
        assert!(
            sqlite
                .export_directory_project(project, &mut directory)
                .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), invalid);
        assert_eq!(fs::read(&source).unwrap(), original);
        assert_eq!(fs::read(&first_target).unwrap(), first_original);
        assert_eq!(fs::read(&first_source).unwrap(), first.to_binary().unwrap());
        fs::write(&target, &original).unwrap();
    }
}

#[test]
fn strict_folder_refresh_rejects_invalid_files_without_changing_the_manifest() {
    use pg_storage::SqliteProjectStore;
    let dir = tempfile::tempdir().unwrap();
    let doc = Document::new(DocumentId::new());
    let (store, m) = SqliteProjectStore::create_folder_with_canvas(
        dir.path(),
        "sample",
        &doc,
        std::path::Path::new("main.graphite"),
    )
    .unwrap();
    let root = dir.path().join("sample");
    let path = root.join("canvases/main.graphite");
    let manifest = fs::read(root.join("project.json")).unwrap();
    for invalid in invalid_snapshots(&doc) {
        fs::write(&path, &invalid).unwrap();
        assert!(store.refresh_folder().is_err());
        assert!(store.load_canvas(m.id, doc.id).is_err());
        assert!(store.save_canvas(m.id, &doc).is_err());
        assert_eq!(fs::read(&path).unwrap(), invalid);
        assert_eq!(fs::read(root.join("project.json")).unwrap(), manifest);
    }
}
