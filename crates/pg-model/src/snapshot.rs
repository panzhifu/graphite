use bincode::Options;
use pg_error::{AppError, AppResult, ErrorCode};
use serde::{Deserialize, Serialize};

use crate::{
    Arena, AssetStore, ComponentStore, Document, DocumentId, Edge, EventLog, Node, NodeId,
    PolicySet, Principal, compute_world_bounds,
};

/// Magic bytes identifying a Graphite binary document.
pub const MAGIC: &[u8; 8] = b"GRAPHITE";
pub const BINARY_VERSION: u32 = 5;

/// On-disk / on-wire representation of a document.
///
/// Only source-of-truth data is stored. Derived data such as the spatial index
/// is rebuilt on load, so a snapshot can never carry a stale cache.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentSnapshot {
    pub format_version: u32,
    pub id: DocumentId,
    pub schema_version: u32,
    pub nodes: Arena<Node>,
    pub edges: Arena<Edge>,
    pub components: ComponentStore,
    pub assets: AssetStore,
    pub event_log: EventLog,
    pub root_ids: Vec<NodeId>,
    pub principals: Vec<(u128, Principal)>,
    pub policies: PolicySet,
    pub version: Vec<(u128, u64)>,
    pub text_buffers: Vec<(u128, crate::TextBuffer)>,
    pub lamport: u64,
    pub clock: u64,
    /// Append-only causal history — the source of truth in the Loro model.
    pub oplog: crate::OpLog,
}

impl DocumentSnapshot {
    pub const FORMAT_VERSION: u32 = 4;

    pub fn check_versions(binary: u32, snapshot: u32) -> AppResult<()> {
        if binary != BINARY_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!("unsupported binary document version {binary}; expected {BINARY_VERSION}"),
            )
            .with_field("version", binary.to_string())
            .with_field("expected_version", BINARY_VERSION.to_string()));
        }
        if snapshot != Self::FORMAT_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!("unsupported snapshot format version {snapshot}"),
            )
            .with_field("format_version", snapshot.to_string())
            .with_field("expected_version", Self::FORMAT_VERSION.to_string()));
        }
        Ok(())
    }

    pub fn from_document(doc: &Document) -> Self {
        Self {
            format_version: Self::FORMAT_VERSION,
            id: doc.id,
            schema_version: doc.schema_version,
            nodes: doc.nodes().clone(),
            edges: doc.edges().clone(),
            components: doc.components().clone(),
            assets: doc.assets().clone(),
            event_log: doc.event_log().clone(),
            root_ids: doc.roots().to_vec(),
            principals: doc
                .principals()
                .iter()
                .map(|(key, value)| (*key, value.clone()))
                .collect(),
            policies: doc.policies().clone(),
            version: doc
                .version()
                .iter()
                .map(|(key, value)| (*key, *value))
                .collect(),
            text_buffers: doc
                .text_buffers()
                .iter()
                .map(|(key, buffer)| (*key, buffer.clone()))
                .collect(),
            lamport: doc.lamport(),
            clock: doc.clock(),
            oplog: doc.oplog().clone(),
        }
    }

    pub fn into_document(self) -> AppResult<Document> {
        Self::check_versions(BINARY_VERSION, self.format_version)?;
        let mut doc = Document::new(self.id);
        doc.schema_version = self.schema_version;
        doc.set_nodes(self.nodes);
        doc.set_edges(self.edges);
        doc.set_components(self.components);
        doc.set_assets(self.assets);
        doc.set_event_log(self.event_log);
        doc.set_root_ids(self.root_ids);
        doc.set_principals(self.principals.into_iter().collect());
        doc.set_policies(self.policies);
        doc.set_version(self.version.into_iter().collect());
        doc.set_text_buffers(self.text_buffers.into_iter().collect());
        doc.set_clocks(self.lamport, self.clock);
        doc.set_oplog(self.oplog);
        doc.oplog.recompute_frontiers();
        doc.rebuild_spatial();
        doc.rebuild_transaction_index();
        Ok(doc)
    }

    /// Serialize to a `.graphite` binary container: magic + version + bincode payload.
    pub fn to_binary(&self) -> AppResult<Vec<u8>> {
        Self::check_versions(BINARY_VERSION, self.format_version)?;
        let payload = bincode::serialize(self).map_err(|error| {
            AppError::operation_failed("failed to serialize snapshot").with_source(error)
        })?;
        let mut bytes = Vec::with_capacity(MAGIC.len() + 4 + payload.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&BINARY_VERSION.to_le_bytes());
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    pub fn from_binary(bytes: &[u8]) -> AppResult<Self> {
        const HEADER: usize = MAGIC.len() + 4;
        if bytes.len() < HEADER {
            return Err(AppError::new(
                ErrorCode::ProjectCorrupted,
                "binary document is shorter than its header",
            ));
        }
        if &bytes[..MAGIC.len()] != MAGIC {
            return Err(AppError::new(
                ErrorCode::ProjectCorrupted,
                "not a graphite binary document",
            ));
        }
        let version = u32::from_le_bytes([
            bytes[MAGIC.len()],
            bytes[MAGIC.len() + 1],
            bytes[MAGIC.len() + 2],
            bytes[MAGIC.len() + 3],
        ]);
        let mut payload = &bytes[HEADER..];
        let format = bincode::deserialize(payload).map_err(|error| {
            AppError::new(ErrorCode::ProjectCorrupted, "missing snapshot format").with_source(error)
        })?;
        Self::check_versions(version, format)?;
        let snapshot: Self = bincode::options()
            .with_fixint_encoding()
            .with_limit(payload.len() as u64)
            .deserialize_from(&mut payload)
            .map_err(|error| {
                AppError::new(
                    ErrorCode::ProjectCorrupted,
                    "failed to decode binary document",
                )
                .with_source(error)
            })?;
        if !payload.is_empty() {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                "unsupported trailing snapshot data",
            ));
        }
        Ok(snapshot)
    }

    pub fn to_bytes(&self) -> AppResult<Vec<u8>> {
        self.to_binary()
    }

    pub fn from_bytes(bytes: &[u8]) -> AppResult<Self> {
        Self::from_binary(bytes)
    }
}

impl Document {
    pub fn snapshot(&self) -> DocumentSnapshot {
        DocumentSnapshot::from_document(self)
    }

    pub fn to_bytes(&self) -> AppResult<Vec<u8>> {
        self.snapshot().to_bytes()
    }

    pub fn to_binary(&self) -> AppResult<Vec<u8>> {
        self.snapshot().to_binary()
    }

    pub fn from_binary(bytes: &[u8]) -> AppResult<Self> {
        DocumentSnapshot::from_binary(bytes)?.into_document()
    }

    pub fn from_bytes(bytes: &[u8]) -> AppResult<Self> {
        DocumentSnapshot::from_bytes(bytes)?.into_document()
    }

    /// Create a shallow clone: drop OpLog history before `frontiers` while
    /// keeping the current DocState as the shallow root. The resulting
    /// document has the same visible state but a truncated history, analogous
    /// to a git shallow clone.
    pub fn shallow_snapshot(&self, frontiers: &crate::Frontiers) -> Self {
        let mut doc = self.clone();
        doc.oplog = self.oplog.shallow_snapshot(frontiers);
        doc
    }

    pub fn rebuild_spatial(&mut self) {
        let ids: Vec<NodeId> = self
            .nodes()
            .iter()
            .map(|(id, _)| NodeId::from_u128(*id))
            .collect();
        for id in ids {
            if let Some(bounds) = compute_world_bounds(id, self.nodes()) {
                self.spatial_mut().upsert(id, bounds);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, ActorId, AttrValue, Attributes, Command, Decision, EventId, KindId, Policy,
        PrincipalKind, ResolvedCommand, Revision, Transaction, TransactionId, Transform2D,
    };

    fn seeded_document() -> Document {
        let mut doc = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::User);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        doc.register_principal(principal);
        doc.policies_mut().add(Policy {
            id: "p".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write],
        });
        let node = NodeId::from_u128(9);
        let tx = TransactionId::from_u128(7);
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
                    transform: Transform2D::at(10.0, 20.0, 30.0, 40.0),
                },
            )],
        ))
        .unwrap();
        doc
    }

    #[test]
    fn binary_round_trip_preserves_document() {
        let mut original = seeded_document();
        let clip = original.assets_mut().put("video/mp4", b"clip");
        let bytes = original.to_bytes().unwrap();
        assert!(bytes.starts_with(crate::MAGIC));
        let restored = Document::from_bytes(&bytes).unwrap();
        assert_eq!(original.snapshot(), restored.snapshot());
        assert_eq!(restored.assets().mime_of(&clip.hash), Some("video/mp4"));
        assert_eq!(restored.spatial().len(), 1);
    }

    #[test]
    fn strict_snapshot_requires_current_versions_and_complete_payload() {
        let mut snapshot = seeded_document().snapshot();
        let bytes = snapshot.to_binary().unwrap();
        assert_eq!(&bytes[8..16], &[5, 0, 0, 0, 4, 0, 0, 0]);
        for (binary, format) in [(4, 2), (4, 4), (5, 2), (5, 3), (6, 4)] {
            let mut invalid = bytes.clone();
            invalid[8] = binary;
            invalid[12] = format;
            assert_eq!(
                Document::from_binary(&invalid).unwrap_err().code,
                ErrorCode::ProjectVersionUnsupported
            );
        }
        for length in [0, 8, 12, 15, bytes.len() - 1] {
            assert_eq!(
                Document::from_binary(&bytes[..length]).unwrap_err().code,
                ErrorCode::ProjectCorrupted
            );
        }
        for version in [2, 3, 5] {
            snapshot.format_version = version;
            assert!(snapshot.to_binary().is_err());
            assert!(snapshot.clone().into_document().is_err());
        }
    }

    #[test]
    fn strict_node_requires_explicit_content_and_size_adjust() {
        let doc = seeded_document();
        let node = doc.nodes().get(NodeId::from_u128(9)).unwrap();
        for field in ["content", "size_adjust"] {
            let mut value = serde_json::to_value(node).unwrap();
            value.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Node>(value).is_err());
        }
    }

    #[test]
    fn binary_rejects_bad_magic_and_version() {
        let original = seeded_document();
        let mut bytes = original.to_binary().unwrap();
        bytes[0] = b'X';
        assert!(Document::from_binary(&bytes).is_err());

        let mut bytes = original.to_binary().unwrap();
        let version_offset = crate::MAGIC.len();
        bytes[version_offset..version_offset + 4].copy_from_slice(&1u32.to_le_bytes());
        let error = Document::from_binary(&bytes).unwrap_err();
        assert_eq!(error.code, ErrorCode::ProjectVersionUnsupported);
        assert!(
            error
                .message
                .contains("unsupported binary document version")
        );
    }

    #[test]
    fn binary_rejects_truncated_header() {
        let error = Document::from_binary(b"GR").unwrap_err();
        assert_eq!(error.code, ErrorCode::ProjectCorrupted);
        assert!(error.message.contains("shorter than its header"));
    }
}
