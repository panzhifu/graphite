use graphite_company_model::{
    CanvasRef, CanvasResolver, DocumentPinService, MarkdownDoc, MarkdownError, PinStatus,
    PinnedDocState, composite_to_markdown, document_title, markdown_to_composite, parse_markdown,
    render_markdown,
};
use graphite_company_model::{CompanyContent, DocumentNode, TEXT_CARD};
use graphite_notes::{COMPOSITE_KIND, CompositeBlocks, SIMPLE_NOTE_KIND, blocks_of};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{
    ActorId, AssetRef, Command, CommandEngine, Document, EventId, NodeId, ReadSet, ResolvedCommand,
    Transaction, TransactionId, Transform2D,
};

fn document_content(
    document: DocumentNode,
    reference: CanvasRef,
) -> AppResult<pg_model::NodeContent> {
    CompanyContent::Document(document)
        .content()
        .map_err(|_| invalid("invalid document content", reference))
}

pub(crate) fn is_document(node: &pg_model::Node) -> bool {
    blocks_of(node).is_some()
        || matches!(
            CompanyContent::read(node),
            Ok(CompanyContent::Document(_) | CompanyContent::Skill(_))
        )
}

fn company_document_payload(node: &pg_model::Node) -> Option<DocumentNode> {
    match CompanyContent::read(node).ok()? {
        CompanyContent::Document(document) => Some(document),
        CompanyContent::Skill(skill) => Some(skill.document),
        _ => None,
    }
}

/// Default placement for a document node created by an import.
pub fn default_document_transform() -> Transform2D {
    Transform2D::at(0.0, 0.0, 320.0, 180.0)
}

/// [`CanvasResolver`] over a single engine's document.
///
/// Hosts with several open canvases supply their own resolver over the
/// loaded documents; this one covers the common single-engine case and
/// is what [`DocumentWorkbenchService::pin`] uses internally. It can
/// also be handed straight to `TaskLedger::start` / `propose_completion`.
pub struct EngineCanvasResolver<'a> {
    document: &'a Document,
}

impl<'a> EngineCanvasResolver<'a> {
    pub fn new(document: &'a Document) -> Self {
        Self { document }
    }
}

impl CanvasResolver for EngineCanvasResolver<'_> {
    fn resolve(&self, canvas_id: pg_model::DocumentId) -> AppResult<&Document> {
        if self.document.id == canvas_id {
            Ok(self.document)
        } else {
            Err(AppError::new(
                ErrorCode::ProjectNotFound,
                format!("canvas {canvas_id} is not loaded in this engine"),
            )
            .with_field("canvas_id", canvas_id.to_string()))
        }
    }
}

fn check_canvas(engine: &CommandEngine, reference: CanvasRef) -> AppResult<()> {
    let actual = engine.document().id;
    if actual != reference.canvas_id {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "document reference belongs to a different canvas than this engine",
        )
        .with_field("expected_canvas_id", reference.canvas_id.to_string())
        .with_field("actual_canvas_id", actual.to_string())
        .with_field("node_id", reference.node_id.to_string()));
    }
    Ok(())
}

fn existing_node(engine: &CommandEngine, reference: CanvasRef) -> AppResult<&pg_model::Node> {
    existing_node_in(engine.document(), reference)
}

fn existing_node_in(document: &Document, reference: CanvasRef) -> AppResult<&pg_model::Node> {
    if document.id != reference.canvas_id {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "document reference belongs to a different canvas than this document",
        )
        .with_field("expected_canvas_id", document.id.to_string())
        .with_field("actual_canvas_id", reference.canvas_id.to_string())
        .with_field("node_id", reference.node_id.to_string()));
    }
    document
        .nodes()
        .get(reference.node_id)
        .ok_or_else(|| unknown_node(reference))
}

pub fn export_document_markdown(document: &Document, reference: CanvasRef) -> AppResult<String> {
    let node = existing_node_in(document, reference)?;
    if node.kind == COMPOSITE_KIND {
        let blocks =
            blocks_of(node).ok_or_else(|| invalid("unsupported document content", reference))?;
        return Ok(render_markdown(&composite_to_markdown(&blocks)?)?);
    }
    if let Some(doc) = company_document_payload(node) {
        let mut body = doc.body;
        if !doc.title.is_empty() && body.title() != Some(doc.title.as_str()) {
            if let Some(graphite_company_model::MarkdownBlock::Heading { level: 1, text }) =
                body.blocks.first_mut()
            {
                *text = doc.title;
            } else {
                body.blocks.insert(
                    0,
                    graphite_company_model::MarkdownBlock::Heading {
                        level: 1,
                        text: doc.title,
                    },
                );
            }
        }
        return Ok(render_markdown(&body)?);
    }
    let text =
        graphite_notes::title(node).ok_or_else(|| invalid("unsupported document", reference))?;
    if text.is_empty() {
        return Err(MarkdownError::EmptyDocument.into());
    }
    Ok(render_markdown(&MarkdownDoc {
        blocks: vec![graphite_company_model::MarkdownBlock::Paragraph { text }],
    })?)
}

fn unknown_node(reference: CanvasRef) -> AppError {
    AppError::new(
        ErrorCode::UnknownNode,
        format!(
            "node {} does not exist in canvas {}",
            reference.node_id, reference.canvas_id
        ),
    )
    .with_field("canvas_id", reference.canvas_id.to_string())
    .with_field("node_id", reference.node_id.to_string())
}

fn invalid(message: impl Into<String>, reference: CanvasRef) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
        .with_field("canvas_id", reference.canvas_id.to_string())
        .with_field("node_id", reference.node_id.to_string())
}

fn reads_for(expected_version: Option<u64>, node_id: NodeId) -> Vec<ReadSet> {
    match expected_version {
        Some(version) => vec![ReadSet::Node {
            id: node_id,
            version,
        }],
        None => Vec::new(),
    }
}

/// Build commands and submit them as one transaction through the engine.
fn submit(
    engine: &mut CommandEngine,
    actor: ActorId,
    reads: Vec<ReadSet>,
    payloads: Vec<ResolvedCommand>,
) -> AppResult<()> {
    let transaction = TransactionId::new();
    let commands = payloads
        .into_iter()
        .map(|payload| {
            Command::new(
                EventId::new(),
                transaction,
                actor,
                engine.revision_for(actor),
                reads_for_command(&reads),
                payload,
            )
        })
        .collect();
    engine
        .submit(Transaction::new(transaction, actor, commands))
        .map_err(AppError::from)?;
    Ok(())
}

fn reads_for_command(reads: &[ReadSet]) -> Vec<ReadSet> {
    reads.to_vec()
}

/// Stateless document workbench service: Markdown import/export and
/// body edits for one `CanvasRef` node, always through the engine.
pub struct DocumentWorkbenchService;

impl DocumentWorkbenchService {
    /// Store asset bytes in the engine's asset store and return the
    /// reference later commands should carry. The hash is computed from
    /// the bytes by `AssetStore`; nothing is invented here.
    pub fn store_asset(engine: &mut CommandEngine, mime: &str, bytes: &[u8]) -> AssetRef {
        engine.put_asset(mime, bytes)
    }

    /// Create a document node at `reference` with the stable
    /// id from the reference. Fails if the canvas does not match this
    /// engine or a node already occupies the id.
    pub fn create_document_node(
        engine: &mut CommandEngine,
        reference: CanvasRef,
        actor: ActorId,
        transform: Transform2D,
    ) -> AppResult<CanvasRef> {
        check_canvas(engine, reference)?;
        if engine.document().nodes().get(reference.node_id).is_some() {
            return Err(invalid(
                "a node already exists at this document reference",
                reference,
            ));
        }
        submit(
            engine,
            actor,
            Vec::new(),
            vec![
                ResolvedCommand::AddNode {
                    id: reference.node_id,
                    kind: TEXT_CARD,
                    parent: None,
                    position: 0,
                    transform,
                },
                ResolvedCommand::SetNodeContent {
                    id: reference.node_id,
                    content: document_content(DocumentNode::new(""), reference)?,
                    expected_version: 0,
                },
            ],
        )?;
        Ok(reference)
    }

    /// Import Markdown text onto the referenced node.
    ///
    /// If the node does not exist yet it is created as a document node
    /// (with the reference's stable `NodeId`) in the same transaction as
    /// the content. `graphite-asset:<hash>` image destinations resolve
    /// against the engine's asset store; an unresolved hash or an
    /// external image fails the whole import before anything is written.
    /// `expected_version`, when given, is enforced by the engine's
    /// optimistic read-set check: a stale expectation fails with a
    /// version-mismatch error and no partial write.
    pub fn import_markdown(
        engine: &mut CommandEngine,
        reference: CanvasRef,
        markdown: &str,
        actor: ActorId,
        expected_version: Option<u64>,
        transform: Transform2D,
    ) -> AppResult<CanvasRef> {
        let doc = parse_markdown(markdown)?;
        Self::import_markdown_doc(engine, reference, &doc, actor, expected_version, transform)
    }

    /// Import an already-parsed [`MarkdownDoc`]; see
    /// [`Self::import_markdown`]. Note that converting Markdown mints
    /// fresh block ids, so re-importing identical text still changes the
    /// content hash; use [`Self::apply_composite_blocks`] with the
    /// existing blocks when an edit must be a true no-op.
    pub fn import_markdown_doc(
        engine: &mut CommandEngine,
        reference: CanvasRef,
        doc: &MarkdownDoc,
        actor: ActorId,
        expected_version: Option<u64>,
        transform: Transform2D,
    ) -> AppResult<CanvasRef> {
        check_canvas(engine, reference)?;
        let assets = &engine.document().assets();
        let blocks = markdown_to_composite(doc, |hash| {
            assets.get_by_hash(hash).map(|_| AssetRef {
                hash: hash.to_owned(),
                mime: assets.mime_of(hash).unwrap_or("").to_owned(),
            })
        })?;

        let id = reference.node_id;
        let mut payloads = Vec::new();
        let title = document_title(doc).unwrap_or_default().to_owned();
        let current = engine.nodes().get(id);
        let existing_skill = current.and_then(|node| match CompanyContent::read(node) {
            Ok(CompanyContent::Skill(skill)) => Some(*skill),
            _ => None,
        });
        if let Some(node) = current {
            if node.flags.contains(pg_model::NodeFlags::LOCKED) || !is_document(node) {
                return Err(invalid("unsupported or locked document", reference));
            }
        } else {
            if expected_version.is_some_and(|v| v != 0) {
                return Err(AppError::new(
                    ErrorCode::StaleData,
                    "missing expected document",
                ));
            }
            payloads.push(ResolvedCommand::AddNode {
                id,
                kind: TEXT_CARD,
                parent: None,
                position: 0,
                transform,
            });
        }
        let content = if current.is_some_and(|n| n.kind == COMPOSITE_KIND) {
            CompositeBlocks { title, ..blocks }
                .content()
                .ok_or_else(|| invalid("invalid blocks", reference))?
        } else if let Some(mut skill) = existing_skill {
            let mut value = DocumentNode::new(title);
            value.body = doc.clone();
            skill.document = value;
            CompanyContent::Skill(Box::new(skill))
                .content()
                .map_err(|_| invalid("invalid skill document content", reference))?
        } else {
            let mut value = DocumentNode::new(title);
            value.body = doc.clone();
            document_content(value, reference)?
        };
        let reads = reads_for(expected_version, id);
        payloads.push(ResolvedCommand::SetNodeContent {
            id,
            content,
            expected_version: engine.version_of(id),
        });
        submit(engine, actor, reads, payloads)?;
        Ok(reference)
    }

    /// Submit an edited composite block list (the existing payload,
    /// edited in place) to the referenced node.
    pub fn apply_composite_blocks(
        engine: &mut CommandEngine,
        reference: CanvasRef,
        blocks: &CompositeBlocks,
        actor: ActorId,
        expected_version: Option<u64>,
    ) -> AppResult<CanvasRef> {
        blocks.validate()?;
        let node = existing_node(engine, reference)?;
        if node.flags.contains(pg_model::NodeFlags::LOCKED) || blocks_of(node).is_none() {
            return Err(invalid("invalid composite document", reference));
        }
        let id = reference.node_id;
        let content = blocks
            .content()
            .ok_or_else(|| invalid("invalid blocks", reference))?;
        let cmd = ResolvedCommand::SetNodeContent {
            id,
            content,
            expected_version: engine.version_of(id),
        };
        submit(engine, actor, reads_for(expected_version, id), vec![cmd])?;
        Ok(reference)
    }

    pub fn replace_plain_text(
        engine: &mut CommandEngine,
        reference: CanvasRef,
        text: &str,
        actor: ActorId,
        expected_version: Option<u64>,
    ) -> AppResult<CanvasRef> {
        let node = existing_node(engine, reference)?;
        if node.kind != SIMPLE_NOTE_KIND || node.flags.contains(pg_model::NodeFlags::LOCKED) {
            return Err(invalid("not an editable simple note", reference));
        }
        let id = reference.node_id;
        let content = graphite_notes::set_title(node, text)
            .ok_or_else(|| invalid("invalid note", reference))?;
        let cmd = ResolvedCommand::SetNodeContent {
            id,
            content,
            expected_version: engine.version_of(id),
        };
        submit(engine, actor, reads_for(expected_version, id), vec![cmd])?;
        Ok(reference)
    }

    pub fn export_markdown_doc(
        engine: &CommandEngine,
        reference: CanvasRef,
    ) -> AppResult<MarkdownDoc> {
        let node = existing_node(engine, reference)?;
        if node.kind == COMPOSITE_KIND {
            let blocks = blocks_of(node)
                .ok_or_else(|| invalid("unsupported document content", reference))?;
            return Ok(composite_to_markdown(&blocks)?);
        }
        if let Some(doc) = company_document_payload(node) {
            let mut body = doc.body;
            if !doc.title.is_empty() && body.title() != Some(doc.title.as_str()) {
                if let Some(graphite_company_model::MarkdownBlock::Heading { level: 1, text }) =
                    body.blocks.first_mut()
                {
                    *text = doc.title;
                } else {
                    body.blocks.insert(
                        0,
                        graphite_company_model::MarkdownBlock::Heading {
                            level: 1,
                            text: doc.title,
                        },
                    );
                }
            }
            return Ok(body);
        }
        let text = graphite_notes::title(node)
            .ok_or_else(|| invalid("unsupported document", reference))?;
        if text.is_empty() {
            return Err(MarkdownError::EmptyDocument.into());
        }
        Ok(MarkdownDoc {
            blocks: vec![graphite_company_model::MarkdownBlock::Paragraph { text }],
        })
    }

    /// Export the referenced node as Markdown text.
    pub fn export_markdown(engine: &CommandEngine, reference: CanvasRef) -> AppResult<String> {
        let doc = Self::export_markdown_doc(engine, reference)?;
        Ok(render_markdown(&doc)?)
    }

    /// Pin the node's current visible content on its canvas. This is
    /// the baseline a task records at `start`.
    pub fn pin(engine: &CommandEngine, reference: CanvasRef) -> AppResult<PinnedDocState> {
        let resolver = EngineCanvasResolver::new(engine.document());
        DocumentPinService::pin(&resolver, reference)
    }

    /// Recheck a node against a previously taken pin.
    pub fn recheck(
        engine: &CommandEngine,
        reference: CanvasRef,
        baseline: &PinnedDocState,
    ) -> AppResult<PinStatus> {
        if baseline.reference != reference {
            return Err(invalid(
                "baseline pin belongs to a different document reference",
                reference,
            ));
        }
        let resolver = EngineCanvasResolver::new(engine.document());
        DocumentPinService::recheck(&resolver, baseline)
    }
}

#[cfg(test)]
#[path = "document_adapter_tests.rs"]
mod tests;
