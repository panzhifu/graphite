//! Local-first document storage.
//!
//! Documents are stored as one binary snapshot per file with a `.graphite`
//! extension. Writes are atomic: a temporary file is written first and renamed
//! into place, so a crash never leaves a half-written document.

use std::path::{Path, PathBuf};

use pg_error::AppResult;
use pg_model::{Document, DocumentId};

use crate::error;

pub const EXTENSION: &str = "graphite";

pub trait DocumentStore {
    fn save(&mut self, document: &Document) -> AppResult<()>;
    fn load(&self, id: DocumentId) -> AppResult<Document>;
    fn list(&self) -> AppResult<Vec<DocumentId>>;
    fn delete(&mut self, id: DocumentId) -> AppResult<()>;
}

#[derive(Debug, Clone)]
pub struct FileSystemStore {
    root: PathBuf,
}

impl FileSystemStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path_for(&self, id: DocumentId) -> PathBuf {
        self.root.join(format!("{id}.{EXTENSION}"))
    }

    pub fn ensure_root(&self) -> AppResult<()> {
        std::fs::create_dir_all(&self.root).map_err(|error| error::io_at(&self.root, error))
    }
}

impl DocumentStore for FileSystemStore {
    fn save(&mut self, document: &Document) -> AppResult<()> {
        self.ensure_root()?;
        let target = self.path_for(document.id);
        if crate::sqlite_store::folder::paths::regular_entry(&target)? {
            let (_, mut file) = crate::CanvasFile::open(&target)?;
            file.save(document)?;
        } else {
            crate::CanvasFile::save_as(&target, document)?;
        }
        log::debug!(target: "pg_storage::store", "saved document");
        Ok(())
    }

    fn load(&self, id: DocumentId) -> AppResult<Document> {
        let path = self.path_for(id);
        let bytes = std::fs::read(&path).map_err(|error| {
            log::error!(target: "pg_storage::store", "failed to load document {id}: {error}");
            if error.kind() == std::io::ErrorKind::NotFound {
                error::not_found(format!("document {id} not found"))
                    .with_source(error)
                    .with_field("document_id", id.to_string())
            } else {
                error::io_at(&path, error)
            }
        })?;
        let doc = crate::canvas_file::decode(&bytes)?;
        if doc.id != id {
            return Err(error::corrupt("Stored canvas identity mismatch"));
        }
        Ok(doc)
    }

    fn list(&self) -> AppResult<Vec<DocumentId>> {
        let entries =
            std::fs::read_dir(&self.root).map_err(|error| error::io_at(&self.root, error))?;
        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| error::io_at(&self.root, error))?;
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some(EXTENSION) {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or("");
            if let Ok(id) = DocumentId::parse(stem) {
                ids.push(id);
            }
        }
        ids.sort();
        Ok(ids)
    }

    fn delete(&mut self, id: DocumentId) -> AppResult<()> {
        let path = self.path_for(id);
        let Some(_guard) = crate::canvas_file::validate_removal(&path, id)? else {
            return Ok(());
        };
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error::io_at(&path, error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{
        Action, ActorId, AttrValue, Attributes, Command, Decision, EventId, KindId, NodeId, Policy,
        Principal, PrincipalKind, ResolvedCommand, Revision, Transaction, TransactionId,
        Transform2D,
    };

    fn document_with_node() -> (Document, NodeId) {
        let mut doc = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::Agent);
        principal
            .attributes
            .insert("role", AttrValue::Str("test".into()));
        doc.register_principal(principal);
        doc.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create],
        });
        let node = NodeId::from_u128(9);
        let tx = TransactionId::from_u128(1);
        doc.commit(Transaction::new(
            tx,
            actor,
            vec![Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(1, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: node,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::identity(),
                },
            )],
        ))
        .unwrap();
        (doc, node)
    }

    #[test]
    fn standalone_round_trip_preserves_current_bytes_and_unknown_payload() {
        use crate::CanvasFile;
        use pg_model::{ComponentId, ComponentSchema};
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("graphite.db");
        fs::write(&blocked, b"unavailable database sentinel").unwrap();
        let original = dir.path().join("画布 原件.graphite");
        let copy = dir.path().join("副本.GRAPHITE");
        let (mut doc, node) = document_with_node();
        let component = ComponentId::new();
        let mut payload = Attributes::new();
        payload.insert(
            "opaque",
            AttrValue::Str(r#"{"future":true,"外部引用":"unknown:42"}"#.into()),
        );
        doc.components_mut()
            .register(ComponentSchema {
                id: component,
                kind: KindId::from_u128(1),
                version: 999,
                fields: vec![],
            })
            .unwrap();
        doc.components_mut()
            .set(node, component, payload.clone())
            .unwrap();
        doc.assets_mut()
            .put("application/octet-stream", b"\0\xff\x01");
        let current = doc.to_binary().unwrap();
        assert_eq!(&current[..12], b"GRAPHITE\x05\0\0\0");
        fs::write(&original, &current).unwrap();
        let (mut loaded, _) = CanvasFile::open(&original).unwrap();
        let mut file = CanvasFile::save_as(&copy, &loaded).unwrap();
        assert_eq!(file.path(), copy);
        assert_eq!(fs::read(&copy).unwrap(), current);
        for contents in [b"first".as_slice(), b"second"] {
            loaded.assets_mut().put("image/png", contents);
            file.save(&loaded).unwrap();
            let recovered = Document::from_binary(&fs::read(&copy).unwrap()).unwrap();
            assert_eq!(recovered.snapshot(), loaded.snapshot());
            assert_eq!(recovered.components().get(node, component), Some(&payload));
        }
        assert_eq!(fs::read(original).unwrap(), current);
        assert_eq!(fs::read(blocked).unwrap(), b"unavailable database sentinel");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn legacy_store_refuses_to_replace_an_unrecognized_canvas() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = FileSystemStore::new(dir.path());
        let doc = Document::new(DocumentId::new());
        let path = store.path_for(doc.id);
        for bytes in [
            b"unsupported".to_vec(),
            Document::new(DocumentId::new()).to_binary().unwrap(),
        ] {
            std::fs::write(&path, &bytes).unwrap();
            assert!(store.save(&doc).is_err());
            assert!(store.load(doc.id).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn save_load_and_list_round_trip() {
        let root =
            std::env::temp_dir().join(format!("graphite-storage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = FileSystemStore::new(&root);
        let (doc, node) = document_with_node();

        store.save(&doc).unwrap();
        assert_eq!(store.list().unwrap(), vec![doc.id]);
        assert!(
            root.join(format!("{}.{}", doc.id, EXTENSION)).exists(),
            "saved file should use the binary extension"
        );

        let restored = store.load(doc.id).unwrap();
        assert!(restored.nodes().get(node).is_some());

        store.delete(doc.id).unwrap();
        assert!(store.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
