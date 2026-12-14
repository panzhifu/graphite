use serde::{Deserialize, Serialize};

use crate::{
    Arena, AssetStore, ComponentStore, Document, DocumentId, Edge, EventLog, Node, NodeId,
    PolicySet, Principal, compute_world_bounds,
};

/// Magic bytes identifying a Graphite binary document.
pub const MAGIC: &[u8; 8] = b"GRAPHITE";
/// Version of the binary container, independent of `DocumentSnapshot::FORMAT_VERSION`.
pub const BINARY_VERSION: u32 = 3;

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
}

impl DocumentSnapshot {
    pub const FORMAT_VERSION: u32 = 1;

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
        }
    }

    pub fn into_document(self) -> Result<Document, String> {
        if self.format_version != Self::FORMAT_VERSION {
            return Err(format!(
                "unsupported snapshot format version {}",
                self.format_version
            ));
        }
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
        doc.rebuild_spatial();
        Ok(doc)
    }

    /// Serialize to a `.graphite` binary container: magic + version + bincode payload.
    pub fn to_binary(&self) -> Result<Vec<u8>, String> {
        let payload = bincode::serialize(self).map_err(|error| error.to_string())?;
        let mut bytes = Vec::with_capacity(MAGIC.len() + 4 + payload.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&BINARY_VERSION.to_le_bytes());
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    pub fn from_binary(bytes: &[u8]) -> Result<Self, String> {
        const HEADER: usize = MAGIC.len() + 4;
        if bytes.len() < HEADER {
            return Err("binary document is shorter than its header".into());
        }
        if &bytes[..MAGIC.len()] != MAGIC {
            return Err("not a graphite binary document".into());
        }
        let version = u32::from_le_bytes([
            bytes[MAGIC.len()],
            bytes[MAGIC.len() + 1],
            bytes[MAGIC.len() + 2],
            bytes[MAGIC.len() + 3],
        ]);
        let payload = &bytes[HEADER..];
        match version {
            BINARY_VERSION => bincode::deserialize(payload),
            2 => decode_v2(payload),
            _ => return Err(format!("unsupported binary document version {version}")),
        }
        .map_err(|error| error.to_string())
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        self.to_binary()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::from_binary(bytes)
    }
}

// Bincode stores fields by position. In v2 the event log follows the blob
// map immediately, so serde defaults cannot supply the new MIME map.
fn decode_v2(payload: &[u8]) -> bincode::Result<DocumentSnapshot> {
    #[derive(Deserialize)]
    struct SnapshotV2 {
        format_version: u32,
        id: DocumentId,
        schema_version: u32,
        nodes: Arena<Node>,
        edges: Arena<Edge>,
        components: ComponentStore,
        blobs: std::collections::BTreeMap<String, Vec<u8>>,
        event_log: EventLog,
        root_ids: Vec<NodeId>,
        principals: Vec<(u128, Principal)>,
        policies: PolicySet,
        version: Vec<(u128, u64)>,
        text_buffers: Vec<(u128, crate::TextBuffer)>,
        lamport: u64,
        clock: u64,
    }

    let old: SnapshotV2 = bincode::deserialize(payload)?;
    Ok(DocumentSnapshot {
        format_version: old.format_version,
        id: old.id,
        schema_version: old.schema_version,
        nodes: old.nodes,
        edges: old.edges,
        components: old.components,
        assets: AssetStore::from_blobs(old.blobs),
        event_log: old.event_log,
        root_ids: old.root_ids,
        principals: old.principals,
        policies: old.policies,
        version: old.version,
        text_buffers: old.text_buffers,
        lamport: old.lamport,
        clock: old.clock,
    })
}

impl Document {
    pub fn snapshot(&self) -> DocumentSnapshot {
        DocumentSnapshot::from_document(self)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        self.snapshot().to_bytes()
    }

    pub fn to_binary(&self) -> Result<Vec<u8>, String> {
        self.snapshot().to_binary()
    }

    pub fn from_binary(bytes: &[u8]) -> Result<Self, String> {
        DocumentSnapshot::from_binary(bytes)?.into_document()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        DocumentSnapshot::from_bytes(bytes)?.into_document()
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
    fn reads_v2_assets_without_consuming_the_following_event_log() {
        let mut doc = seeded_document();
        let asset = doc.assets_mut().put("image/png", b"legacy-image");
        let snap = doc.snapshot();
        // Version 2 stored only the blob map at the asset position.
        let blobs =
            std::collections::BTreeMap::from([(asset.hash.clone(), b"legacy-image".to_vec())]);
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&2_u32.to_le_bytes());
        bincode::serialize_into(
            &mut bytes,
            &(
                snap.format_version,
                snap.id,
                snap.schema_version,
                &snap.nodes,
                &snap.edges,
                &snap.components,
                blobs,
                &snap.event_log,
                &snap.root_ids,
                &snap.principals,
                &snap.policies,
                &snap.version,
                &snap.text_buffers,
                snap.lamport,
                snap.clock,
            ),
        )
        .unwrap();
        let restored = Document::from_binary(&bytes).unwrap();
        assert_eq!(
            restored.assets().get(&asset),
            Some(b"legacy-image".as_slice())
        );
        assert_eq!(restored.assets().mime_of(&asset.hash), None);
        assert_eq!(restored.event_log(), doc.event_log());
        assert_eq!(restored.nodes(), doc.nodes());
        assert_eq!(restored.roots(), doc.roots());
        assert_eq!(restored.clock(), doc.clock());
        assert_eq!(
            Document::from_binary(&restored.to_binary().unwrap())
                .unwrap()
                .snapshot(),
            restored.snapshot()
        );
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
        assert!(error.contains("unsupported binary document version"));
    }

    #[test]
    fn binary_rejects_truncated_header() {
        let error = Document::from_binary(b"GR").unwrap_err();
        assert!(error.contains("shorter than its header"));
    }
}
