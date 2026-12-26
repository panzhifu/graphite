//! Read-only cross-canvas document references and content pins.
//!
//! A pin captures the starting visible state of one node on one canvas:
//! the node's existing version counter plus a stable content hash.
//! The hash is SHA-256 (lowercase hex) over the JSON serialization of a
//! versioned canonical payload (`graphite-node-content-v2`). The payload
//! covers canvas/node identity, kind, parent/children, transform, flags,
//! attributes, size adjustment, the visible CRDT text, component values,
//! and material references: `asset_hash`/`mime`/`poster_hash` attributes
//! plus every `AssetRef` carried by composite blocks, sorted by
//! `(hash, mime)` so storage order cannot change the result. `BTreeMap`
//! backed attributes and port values serialize in sorted-key order, while
//! children and block order are preserved because they are content.
//! History metadata (node revision, OpLog, event log, undo stack, clocks)
//! is deliberately excluded: undo/redo and remote replay still describe
//! the same visible content when they restore it, and this service never
//! reads `UndoManager`.
//!
//! Loading: `pg-storage` can already load by `DocumentId`
//! (`FileSystemStore::load`, `SqliteProjectStore::load_canvas` per
//! project) and returns owned documents. This pure crate therefore takes
//! a [`CanvasResolver`] that yields an already-loaded `&Document`; the
//! host (which owns open engines/projects) supplies it. No second
//! document index is built here.
use std::collections::BTreeMap;

use pg_error::{AppError, AppResult, ErrorCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use pg_model::{AssetRef, Document, DocumentId, NodeId};

/// A node reference is scoped by its owning canvas; NodeId alone is insufficient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CanvasRef {
    pub canvas_id: DocumentId,
    pub node_id: NodeId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedDocState {
    pub reference: CanvasRef,
    pub version: u64,
    /// Lowercase SHA-256 of the versioned canonical visible-content payload.
    pub content_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinStatus {
    Unchanged,
    Changed,
}

pub trait CanvasResolver {
    fn resolve(&self, canvas_id: DocumentId) -> AppResult<&Document>;
}

#[derive(Default)]
pub struct MemoryCanvasResolver<'a> {
    documents: BTreeMap<DocumentId, &'a Document>,
}

impl<'a> MemoryCanvasResolver<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, document: &'a Document) -> Option<&'a Document> {
        self.documents.insert(document.id, document)
    }
}

impl CanvasResolver for MemoryCanvasResolver<'_> {
    fn resolve(&self, canvas_id: DocumentId) -> AppResult<&Document> {
        self.documents.get(&canvas_id).copied().ok_or_else(|| {
            AppError::new(
                ErrorCode::ProjectNotFound,
                format!("canvas {canvas_id} is not loaded"),
            )
            .with_field("canvas_id", canvas_id.to_string())
        })
    }
}

pub struct DocumentPinService;

impl DocumentPinService {
    pub fn pin(resolver: &impl CanvasResolver, reference: CanvasRef) -> AppResult<PinnedDocState> {
        let document = checked_document(resolver, reference)?;
        Ok(PinnedDocState {
            reference,
            version: document.version_of(reference.node_id),
            content_hash: content_hash(document, reference.node_id)?,
        })
    }

    /// Version is a cheap hint only; the hash decides equality because undo and
    /// remote replay do not promise monotonic per-node version increments.
    pub fn recheck(resolver: &impl CanvasResolver, pin: &PinnedDocState) -> AppResult<PinStatus> {
        let current = Self::pin(resolver, pin.reference)?;
        Ok(if current.content_hash == pin.content_hash {
            PinStatus::Unchanged
        } else {
            PinStatus::Changed
        })
    }
}

fn checked_document(resolver: &impl CanvasResolver, reference: CanvasRef) -> AppResult<&Document> {
    let document = resolver.resolve(reference.canvas_id)?;
    if document.id != reference.canvas_id {
        return Err(AppError::new(
            ErrorCode::StaleData,
            "canvas resolver returned a mismatched document",
        )
        .with_field("expected_canvas_id", reference.canvas_id.to_string())
        .with_field("actual_canvas_id", document.id.to_string()));
    }
    if document.nodes().get(reference.node_id).is_none() {
        return Err(AppError::new(
            ErrorCode::UnknownNode,
            format!(
                "node {} does not exist in canvas {}",
                reference.node_id, reference.canvas_id
            ),
        )
        .with_field("canvas_id", reference.canvas_id.to_string())
        .with_field("node_id", reference.node_id.to_string()));
    }
    Ok(document)
}

#[derive(Serialize)]
struct CanonicalNode<'a> {
    format: &'static str,
    canvas_id: DocumentId,
    node_id: NodeId,
    kind: pg_model::KindId,
    content: &'a pg_model::NodeContent,
    parent: Option<NodeId>,
    children: &'a [NodeId],
    transform: pg_model::Transform2D,
    flags: u32,
    attributes: &'a pg_model::Attributes,
    size_adjust: pg_model::SizeAdjust,
    text: String,
    components: Vec<(pg_model::ComponentSchema, pg_model::Attributes)>,
    assets: Vec<AssetRef>,
}

fn content_hash(document: &Document, node_id: NodeId) -> AppResult<String> {
    let node = document.nodes().get(node_id).ok_or_else(|| {
        AppError::new(
            ErrorCode::UnknownNode,
            format!("node {node_id} does not exist"),
        )
        .with_field("node_id", node_id.to_string())
    })?;
    let mut assets = Vec::new();
    for key in ["asset_hash", "poster_hash"] {
        if let Some(pg_model::AttrValue::Str(hash)) = node.attributes.get(key) {
            let mime = if key == "poster_hash" {
                "image/png"
            } else {
                match node.attributes.get("mime") {
                    Some(pg_model::AttrValue::Str(mime)) => mime.as_str(),
                    _ => "",
                }
            };
            assets.push(AssetRef {
                hash: hash.clone(),
                mime: mime.to_owned(),
            });
        }
    }
    assets.sort_by(|a, b| (&a.hash, &a.mime).cmp(&(&b.hash, &b.mime)));
    let canonical = CanonicalNode {
        format: "graphite-node-content-v2",
        canvas_id: document.id,
        node_id,
        kind: node.kind,
        content: &node.content,
        parent: node.parent,
        children: &node.children,
        transform: node.transform,
        flags: node.flags.bits(),
        attributes: &node.attributes,
        size_adjust: node.size_adjust,
        text: document.text_of(node_id),
        components: document.components().components_for_node(node_id),
        assets,
    };
    let bytes = serde_json::to_vec(&canonical).map_err(|error| {
        AppError::operation_failed("failed to serialize canonical node content").with_source(error)
    })?;
    Ok(Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
