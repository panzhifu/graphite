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

#[test]
fn legacy_container_is_read_without_rewriting_and_only_explicit_save_upgrades() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.graphite");
    let doc = Document::new(DocumentId::new());
    let mut bytes = doc.to_binary().unwrap();
    // Empty arenas and logs have identical v4 and v5 bodies.
    bytes[8..16].copy_from_slice(&[4, 0, 0, 0, 2, 0, 0, 0]);
    fs::write(&path, &bytes).unwrap();
    let (loaded, mut file) = CanvasFile::open(&path).unwrap();
    assert_eq!(loaded.snapshot(), doc.snapshot());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    file.save(&loaded).unwrap();
    assert_eq!(fs::read(&path).unwrap(), doc.to_binary().unwrap());
    for (container, inner) in [(4, 3), (5, 2), (6, 3), (5, 99)] {
        let mut invalid = bytes.clone();
        invalid[8] = container;
        invalid[12] = inner;
        fs::write(&path, &invalid).unwrap();
        assert_eq!(
            CanvasFile::open(&path).unwrap_err().code,
            ErrorCode::ProjectVersionUnsupported
        );
        assert!(file.save(&loaded).is_err());
        assert_eq!(fs::read(&path).unwrap(), invalid);
    }
    bytes.push(0);
    assert_eq!(
        Document::from_binary(&bytes).unwrap_err().code,
        ErrorCode::ProjectVersionUnsupported
    );
}
