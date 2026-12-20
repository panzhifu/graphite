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
        let temporary = target.with_extension(format!("{EXTENSION}.tmp"));
        let bytes = document.to_binary()?;
        std::fs::write(&temporary, bytes).map_err(|error| error::io_at(&temporary, error))?;
        std::fs::rename(&temporary, &target).map_err(|error| error::io_at(&temporary, error))?;
        log::debug!(target: "pg_storage::store", "saved document {} ({} bytes)", document.id, std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0));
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
        Document::from_bytes(&bytes)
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
