use super::*;
use pg_model::{Document, DocumentId};

#[cfg(windows)]
use tempfile::tempdir;

#[cfg(not(windows))]
fn tempdir() -> std::io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)
}

fn project(parent: &Path) -> (PathBuf, ProjectId) {
    let (store, manifest) = SqliteProjectStore::create_folder(parent, "星海").unwrap();
    (store.folder_root().unwrap().to_owned(), manifest.id)
}

#[test]
fn round_trip_preserves_original_name_canvas_and_extra_files() {
    let temp = tempdir().unwrap();
    let doc = Document::new(DocumentId::new());
    let (store, manifest) = SqliteProjectStore::create_folder_with_canvas(
        temp.path(),
        "星海",
        &doc,
        Path::new("main.graphite"),
    )
    .unwrap();
    let root = store.folder_root().unwrap().to_owned();
    store.rename_project("Display name").unwrap();
    drop(store);
    fs::write(root.join("notes"), b"keep").unwrap();
    let before = fs::read(root.join(MANIFEST_FILE)).unwrap();
    let moved = SqliteProjectStore::trash_project_folder(&root, manifest.id).unwrap();
    assert!(!root.exists());
    let entry = moved.parent().unwrap();
    assert_eq!(entry.parent().unwrap(), temp.path().join(TRASH));
    assert_eq!(moved.file_name(), root.file_name());
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(entry.join(RECORD)).unwrap()).unwrap();
    assert_eq!(saved["original_path"], root.to_str().unwrap());
    assert_eq!(fs::read(moved.join(MANIFEST_FILE)).unwrap(), before);
    assert!(SqliteProjectStore::trash_project_folder(&moved, manifest.id).is_err());
    SqliteProjectStore::restore_project_folder(&moved, &root, manifest.id).unwrap();
    assert!(!entry.exists());
    assert_eq!(fs::read(root.join("notes")).unwrap(), b"keep");
    let (store, reopened) = SqliteProjectStore::open_folder(&root).unwrap();
    assert_eq!(reopened.id, manifest.id);
    assert_eq!(store.load_canvas(manifest.id, doc.id).unwrap().id, doc.id);
}

#[test]
fn wrong_identity_or_changed_record_leaves_project_in_place() {
    let temp = tempdir().unwrap();
    let (root, id) = project(temp.path());
    let wrong = ProjectId::new();
    assert!(SqliteProjectStore::trash_project_folder(&root, wrong).is_err());
    assert!(!temp.path().join(TRASH).exists());
    let moved = SqliteProjectStore::trash_project_folder(&root, id).unwrap();
    assert!(SqliteProjectStore::restore_project_folder(&moved, &root, wrong).is_err());
    let other = root.with_file_name("elsewhere");
    assert!(SqliteProjectStore::restore_project_folder(&moved, &other, id).is_err());
    assert!(!other.exists());
    let record_path = moved.parent().unwrap().join(RECORD);
    fs::write(&record_path, record(&root, wrong).to_string()).unwrap();
    assert!(SqliteProjectStore::restore_project_folder(&moved, &root, wrong).is_err());
    fs::write(record_path, record(&other, id).to_string()).unwrap();
    assert!(SqliteProjectStore::restore_project_folder(&moved, &root, id).is_err());
    assert!(moved.is_dir());
    assert!(!root.exists());
}

#[test]
fn restore_conflicts_and_repeated_names_preserve_both_projects() {
    let temp = tempdir().unwrap();
    let (root, id) = project(temp.path());
    let first = SqliteProjectStore::trash_project_folder(&root, id).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(SqliteProjectStore::restore_project_folder(&first, &root, id).is_err());
    fs::remove_dir(&root).unwrap();
    let (_, second_id) = project(temp.path());
    assert!(SqliteProjectStore::restore_project_folder(&first, &root, id).is_err());
    assert_eq!(read_manifest(&root).unwrap().id, second_id);
    let second = SqliteProjectStore::trash_project_folder(&root, second_id).unwrap();
    assert_ne!(first, second);
    SqliteProjectStore::restore_project_folder(&first, &root, id).unwrap();
    assert_eq!(read_manifest(&root).unwrap().id, id);
    assert_eq!(read_manifest(&second).unwrap().id, second_id);
}

#[test]
fn invalid_project_or_unsafe_path_cannot_be_moved() {
    let temp = tempdir().unwrap();
    let (root, id) = project(temp.path());
    for path in [
        Path::new("星海"),
        &root.join("."),
        &root.join("../星海"),
        &root.join(CANVAS_DIR),
    ] {
        assert!(SqliteProjectStore::trash_project_folder(path, id).is_err());
    }
    fs::remove_dir(root.join(CANVAS_DIR)).unwrap();
    assert!(SqliteProjectStore::trash_project_folder(&root, id).is_err());
    fs::create_dir(root.join(CANVAS_DIR)).unwrap();
    fs::write(root.join(MANIFEST_FILE), b"{}").unwrap();
    assert!(SqliteProjectStore::trash_project_folder(&root, id).is_err());
    assert!(root.exists());
    assert!(!temp.path().join(TRASH).exists());
}

#[cfg(any(unix, windows))]
#[test]
fn linked_trash_or_nested_directory_is_rejected() {
    let temp = tempdir().unwrap();
    let (root, id) = project(temp.path());
    let external = temp.path().join("external");
    fs::create_dir(&external).unwrap();
    for link in [temp.path().join(TRASH), root.join("assets/link")] {
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, &link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", "New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_EXTERNAL -ErrorAction Stop"])
            .env("TEST_LINK", &link).env("TEST_EXTERNAL", &external)
            .output().unwrap().status.success());
        assert!(SqliteProjectStore::trash_project_folder(&root, id).is_err());
        assert!(root.is_dir());
        assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
        #[cfg(unix)]
        fs::remove_file(link).unwrap();
        #[cfg(windows)]
        fs::remove_dir(link).unwrap();
    }
}
