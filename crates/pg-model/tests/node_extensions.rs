use pg_model::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const ACTOR: ActorId = ActorId::from_u128(7);
const A: NodeId = NodeId::from_u128(1);
const B: NodeId = NodeId::from_u128(2);
const KIND: KindId = KindId::from_u128(205);
const EDGE: EdgeId = EdgeId::from_u128(3);

fn doc() -> Document {
    let mut doc = Document::default();
    doc.register_principal(Principal::new(ACTOR, PrincipalKind::User));
    doc.policies_mut().add(Policy {
        id: "allow".into(),
        effect: Decision::Allow,
        actor: Attributes::new(),
        resource: Attributes::new(),
        actions: vec![Action::Create, Action::Write, Action::Delete],
    });
    doc
}
fn commit(doc: &mut Document, commands: Vec<ResolvedCommand>) -> Result<(), Conflict> {
    let id = TransactionId::new();
    let commands = commands
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            Command::new(
                EventId::new(),
                id,
                ACTOR,
                Revision::new(doc.lamport() + i as u64 + 1, ACTOR),
                vec![],
                c,
            )
        })
        .collect();
    doc.commit_silent(Transaction::new(id, ACTOR, commands))
}
fn add(id: NodeId, parent: Option<NodeId>) -> ResolvedCommand {
    ResolvedCommand::AddNode {
        id,
        kind: KIND,
        parent,
        position: 0,
        transform: Transform2D::at(0., 0., 60., 50.),
    }
}
fn edge(id: EdgeId) -> ResolvedCommand {
    ResolvedCommand::AddEdge {
        id,
        kind: KIND,
        source: A,
        target: B,
    }
}
fn flag(flags: u32) -> ResolvedCommand {
    ResolvedCommand::SetNodeFlags {
        id: A,
        flags,
        enabled: true,
    }
}
fn attr(id: NodeId, key: &str, value: &str) -> ResolvedCommand {
    ResolvedCommand::SetAttribute {
        target: AttributeTarget::Node(id),
        key: key.into(),
        value: AttrValue::Str(value.into()),
    }
}
fn loaded(doc: &Document) -> Document {
    let bytes = DocumentSnapshot::from_document(doc).to_binary().unwrap();
    DocumentSnapshot::from_binary(&bytes)
        .unwrap()
        .into_document()
        .unwrap()
}

#[derive(Debug)]
struct Rules(AtomicUsize);
impl DocumentRules for Rules {
    fn visibility(&self, doc: &Document) -> NodeVisibility {
        self.0.fetch_add(1, Ordering::Relaxed);
        let mut state = NodeVisibility::default();
        if doc
            .nodes()
            .get(A)
            .is_some_and(|n| n.flags.contains(NodeFlags::COLLAPSED))
        {
            state.collapsed.insert(A);
            if doc.has_plain_edge(A, B) {
                state.hidden.insert(B);
            }
        }
        state
    }
    fn validate_edge(&self, doc: &Document, command: &ResolvedCommand) -> Result<(), Conflict> {
        if matches!(command, ResolvedCommand::AddEdge { .. }) && doc.has_plain_edge(A, B) {
            return Err(Conflict::Invalid {
                reason: "duplicate relation".into(),
            });
        }
        Ok(())
    }
}

#[test]
fn visibility_cached_per_document_refreshes_on_undo_redo_load_and_sync() {
    static RULES: Rules = Rules(AtomicUsize::new(0));
    let mut source = doc().with_rules(&RULES);
    commit(&mut source, vec![add(A, None), add(B, None), edge(EDGE)]).unwrap();
    let mut peer = Document::new(source.id).with_rules(&RULES);
    peer.apply_changes(&source.changes_since(None)).unwrap();
    assert!(source.is_edge_visible(EDGE));
    let calls = RULES.0.load(Ordering::Relaxed);
    assert!(source.is_node_visible(B));
    assert!(source.is_edge_visible(EDGE));
    assert_eq!(calls, RULES.0.load(Ordering::Relaxed));
    let retained = source.clone();
    assert!(peer.is_node_visible(B));
    commit(&mut source, vec![flag(NodeFlags::COLLAPSED.bits())]).unwrap();
    assert!(!source.is_edge_visible(EDGE));
    assert!(retained.is_node_visible(B));
    peer.apply_changes(&source.changes_since(None)).unwrap();
    assert!(!peer.is_node_visible(B));
    assert!(peer.undo_manager().is_empty());
    let fresh = loaded(&source);
    assert!(fresh.is_node_visible(B));
    assert!(!fresh.with_rules(&RULES).is_node_visible(B));
    source.undo_via_manager().unwrap();
    assert!(source.is_node_visible(B));
    peer.apply_changes(&source.changes_since(None)).unwrap();
    assert!(peer.is_edge_visible(EDGE));
    source.redo_via_manager().unwrap();
    assert!(!source.is_node_visible(B));
    peer.apply_changes(&source.changes_since(None)).unwrap();
    assert!(!peer.is_edge_visible(EDGE));
    commit(&mut source, vec![ResolvedCommand::RemoveEdge { id: EDGE }]).unwrap();
    assert!(source.is_node_visible(B));
    source.undo_via_manager().unwrap();
    assert!(!source.is_node_visible(B));
}

#[test]
fn edge_rules_stage_atomically_and_remote_conflicts_remain_idempotent() {
    static RULES: Rules = Rules(AtomicUsize::new(0));
    let another = EdgeId::new();
    let mut ruled = doc().with_rules(&RULES);
    let original = ruled.clone();
    assert!(
        commit(
            &mut ruled,
            vec![add(A, None), add(B, None), edge(EDGE), edge(another)]
        )
        .is_err()
    );
    assert_eq!(ruled, original);
    let mut plain = doc();
    commit(
        &mut plain,
        vec![
            add(A, None),
            add(B, None),
            edge(EDGE),
            edge(another),
            flag(NodeFlags::HIDDEN.bits()),
        ],
    )
    .unwrap();
    assert!(plain.is_edge_visible(EDGE));
    assert!(!plain.is_node_visible(A));
    assert_eq!(plain.edges().len(), 2);
    let changes = plain.changes_since(None);
    assert_eq!(ruled.apply_changes(&changes).unwrap(), 5);
    assert_eq!(ruled.apply_changes(&changes).unwrap(), 0);
    assert_eq!(ruled.edges().len(), 1);
    assert!(!ruled.is_edge_visible(EDGE));
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
struct Content {
    schema_version: u32,
    body: String,
    reference: String,
}
impl NodePayload for Content {
    const KIND: KindId = KIND;
    const KEY: &'static str = "test.content";
    const VERSION: u32 = 1;
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}
fn params() -> PasteParams {
    PasteParams {
        actor: ACTOR,
        target_center: Point2D::ORIGIN,
        transaction: TransactionId::new(),
    }
}

#[test]
fn payload_copy_preserves_unknown_bytes_flags_and_references_remaps_only_graph_ids() {
    let mut source = doc();
    let mut content = Content {
        schema_version: 1,
        body: "正文".into(),
        reference: A.to_string(),
    };
    let encoded = content.encode().unwrap();
    let unknown = r#"{ "schema_version":91, "extra": [null, 7, "保留"] }"#;
    let bits = NodeFlags::LOCKED.bits() | 1 << 10;
    commit(
        &mut source,
        vec![
            add(A, None),
            add(B, Some(A)),
            flag(bits),
            attr(A, Content::KEY, &encoded),
            attr(B, Content::KEY, unknown),
            edge(EDGE),
        ],
    )
    .unwrap();
    let mut target = loaded(&source);
    let plugins = PluginRegistry::new();
    assert!(!plugins.recognizes_kind(KIND));
    let rendered = build_render_tree(&target, &plugins);
    assert!(matches!(
        rendered.get(B).unwrap().descriptor,
        RenderDescriptor::Rect { .. }
    ));
    let payload = copy_graph(&target, &[A]).unwrap();
    let from_json =
        ClipboardPayload::parse_system_json(&payload.to_system_json().unwrap()).unwrap();
    let params = params();
    let plan = paste_commands(&from_json, &target, &params, &mut target.lamport()).unwrap();
    let x = plan.new_root_ids[0];
    target
        .commit_silent(Transaction::new(params.transaction, ACTOR, plan.commands))
        .unwrap();
    let node = target.nodes().get(x).unwrap();
    let y = node.children[0];
    assert_ne!(x, A);
    assert_ne!(y, B);
    assert_eq!(node.flags.bits(), bits);
    assert_eq!(node.kind, KIND);
    assert_eq!(node.attributes, source.nodes().get(A).unwrap().attributes);
    assert_eq!(
        target
            .nodes()
            .get(y)
            .unwrap()
            .attributes
            .get(Content::KEY)
            .unwrap()
            .as_str(),
        Some(unknown)
    );
    assert!(target.has_plain_edge(x, y));
    assert!(!target.has_plain_edge(A, y));
    content.body = "副本".into();
    commit(
        &mut target,
        vec![attr(x, Content::KEY, &content.encode().unwrap())],
    )
    .unwrap();
    assert_eq!(
        target
            .nodes()
            .get(A)
            .unwrap()
            .attributes
            .get(Content::KEY)
            .unwrap()
            .as_str(),
        Some(encoded.as_str())
    );
    assert_eq!(
        Content::decode(
            target
                .nodes()
                .get(x)
                .unwrap()
                .attributes
                .get(Content::KEY)
                .unwrap()
                .as_str()
                .unwrap()
        )
        .unwrap()
        .reference,
        A.to_string()
    );
    commit(&mut target, vec![ResolvedCommand::RemoveNode { id: x }]).unwrap();
    target.undo_via_manager().unwrap();
    assert_eq!(target.nodes().get(x).unwrap().children, vec![y]);
    assert!(target.has_plain_edge(x, y));
}

#[test]
fn missing_component_and_invalid_hierarchy_reject_without_advancing_sequence() {
    let mut source = doc();
    let component = ComponentId::new();
    source
        .components_mut()
        .register(ComponentSchema {
            id: component,
            kind: KIND,
            version: 1,
            fields: vec![],
        })
        .unwrap();
    commit(
        &mut source,
        vec![
            add(A, None),
            ResolvedCommand::SetComponent {
                node: A,
                component,
                values: Attributes::new(),
            },
        ],
    )
    .unwrap();
    let mut payload = copy_graph(&source, &[A]).unwrap();
    let mut seq = 10;
    assert!(paste_commands(&payload, &doc(), &params(), &mut seq).is_err());
    payload.nodes[0].parent = Some(B);
    assert!(paste_commands(&payload, &source, &params(), &mut seq).is_err());
    assert_eq!(seq, 10);
}

#[test]
fn composite_payload_keeps_both_wire_versions_and_distinct_editor_kind() {
    assert_eq!(NOTE_KIND, KindId::from_u128(10));
    assert_eq!(SIMPLE_NOTE_KIND, KindId::from_u128(11));
    for v in [1, 2] {
        let raw = format!(r#"{{"version":{v},"blocks":[]}}"#);
        let blocks = CompositeBlocks::decode(&raw).unwrap();
        assert!(blocks.version_ok());
        assert_eq!(blocks.to_json(), raw);
        assert_eq!(CompositeBlocks::from_json(&raw).unwrap(), blocks);
    }
}

struct Extension(&'static str, KindId, &'static str);
impl Plugin for Extension {
    fn id(&self) -> &str {
        self.0
    }
    fn node_kinds(&self) -> Vec<KindId> {
        vec![self.1]
    }
    fn node_type(&self, kind: KindId) -> Option<NodeTypeDescriptor> {
        Some(NodeTypeDescriptor {
            kind,
            display_name: self.0.into(),
            icon: None,
            default_size: (10., 10.),
            aliases: vec![],
            creatable: true,
            ports: None,
        })
    }
    fn component_schemas(&self) -> Vec<ComponentSchema> {
        vec![]
    }
    fn operations(&self) -> Vec<NodeOperationDescriptor> {
        vec![NodeOperationDescriptor {
            id: self.2.into(),
            kind: Some(self.1),
            label: self.0.into(),
            parameters: serde_json::Value::Null,
        }]
    }
}

#[test]
fn strict_plugin_registration_rejects_each_collision_without_partial_indexes() {
    let other = KindId::new();
    let mut registry = PluginRegistry::new();
    registry
        .register_unique(Box::new(Extension("first", KIND, "edit")))
        .unwrap();
    for collision in [
        Extension("first", other, "new"),
        Extension("second", KIND, "new"),
        Extension("second", other, "edit"),
    ] {
        assert!(registry.register_unique(Box::new(collision)).is_err());
        assert_eq!(registry.plugin_ids(), vec!["first"]);
        assert!(registry.node_type(other).is_none());
        assert_eq!(registry.node_type(KIND).unwrap().display_name, "first");
        assert_eq!(registry.operations_for(KIND).len(), 1);
        assert!(registry.operations_for(other).is_empty());
    }
}

#[test]
fn typed_editor_refuses_unknown_kind_version_and_fields_without_rewriting_original() {
    let mut registry = PluginRegistry::new();
    let mut node = Node::new(KIND, Transform2D::identity(), Revision::new(1, ACTOR));
    let content = Content {
        schema_version: 1,
        body: "old".into(),
        reference: "ref/7".into(),
    };
    node.attributes
        .insert(Content::KEY, AttrValue::Str(content.encode().unwrap()));
    assert!(registry.editable_payload::<Content>(&node).is_none());
    registry
        .register_unique(Box::new(Extension("first", KIND, "edit")))
        .unwrap();
    assert_eq!(registry.editable_payload::<Content>(&node), Some(content));
    for raw in [
        r#"{"schema_version":2,"body":"old","reference":"ref/7"}"#,
        r#"{"schema_version":1,"body":"old","reference":"ref/7","unknown":42}"#,
    ] {
        node.attributes
            .insert(Content::KEY, AttrValue::Str(raw.into()));
        assert!(registry.editable_payload::<Content>(&node).is_none());
        assert_eq!(
            node.attributes.get(Content::KEY).unwrap().as_str(),
            Some(raw)
        );
    }
}

fn paste_copy(document: &mut Document, selection: &[NodeId]) -> PastePlan {
    let source = copy_graph(document, selection).unwrap();
    let payload = ClipboardPayload::parse_system_json(&source.to_system_json().unwrap()).unwrap();
    let params = params();
    let plan = paste_commands(&payload, document, &params, &mut document.lamport()).unwrap();
    document
        .commit_silent(Transaction::new(
            params.transaction,
            ACTOR,
            plan.commands.clone(),
        ))
        .unwrap();
    plan
}

#[test]
fn copy_in_payload_order_keeps_shared_reference_and_rebuilds_only_internal_links() {
    let mut canvas = doc();
    let outside = NodeId::from_u128(20);
    let reference = B.to_string();
    let content = |body: &str| {
        Content {
            schema_version: 1,
            reference: reference.clone(),
            body: body.into(),
        }
        .encode()
        .unwrap()
    };
    commit(
        &mut canvas,
        vec![
            add(B, None),
            add(A, Some(B)),
            add(outside, None),
            attr(B, Content::KEY, &content("parent")),
            attr(A, Content::KEY, &content("child")),
            edge(EDGE),
            ResolvedCommand::AddEdge {
                id: EdgeId::new(),
                kind: KIND,
                source: A,
                target: outside,
            },
        ],
    )
    .unwrap();
    let plan = paste_copy(&mut canvas, &[B, A]);
    assert_eq!(plan.new_node_ids.len(), 2);
    let parent = plan.new_root_ids[0];
    let child = canvas.nodes().get(parent).unwrap().children[0];
    assert_eq!(plan.new_node_ids, [parent, child]);
    assert_ne!(parent, child);
    assert_eq!(canvas.nodes().get(child).unwrap().parent, Some(parent));
    assert_eq!(canvas.edges().len(), 3);
    assert!(canvas.has_plain_edge(child, parent));
    assert!(!canvas.has_plain_edge(child, outside));
    assert!(
        canvas
            .edges()
            .iter()
            .any(|(key, e)| *key != EDGE.get().as_u128()
                && e.source == child
                && e.target == parent)
    );
    let restored = loaded(&canvas);
    for (id, body) in [
        (A, "child"),
        (B, "parent"),
        (child, "child"),
        (parent, "parent"),
    ] {
        let raw = restored
            .nodes()
            .get(id)
            .unwrap()
            .attributes
            .get(Content::KEY)
            .unwrap()
            .as_str()
            .unwrap();
        assert_eq!(raw, content(body));
        assert_eq!(Content::decode(raw).unwrap().reference, reference);
    }
    canvas.undo_last().unwrap();
    assert_eq!(canvas.nodes().len(), 3);
    assert!(canvas.has_plain_edge(A, outside));
    canvas.redo_via_manager().unwrap();
    assert!(canvas.has_plain_edge(child, parent));
}

fn note(id: NodeId, kind: KindId) -> ResolvedCommand {
    ResolvedCommand::AddNode {
        id,
        kind,
        parent: None,
        position: 0,
        transform: Transform2D::at(2., 3., 120., 80.),
    }
}

#[test]
fn existing_note_kinds_reopen_copy_and_keep_unknown_fields_opaque() {
    let mut source = doc();
    let original = r#"{"version":1,"blocks":[{"id":"01890000-0000-7000-8000-000000000001","kind":"paragraph","text":"正文"}]}"#;
    commit(
        &mut source,
        vec![
            note(A, KindId::from_u128(10)),
            attr(A, BLOCKS_KEY, original),
            note(B, KindId::from_u128(11)),
            attr(B, "title", "标题"),
            attr(B, "body", "保留正文"),
            attr(B, "extra", "扩展"),
        ],
    )
    .unwrap();
    let mut target = loaded(&source);
    let plan = paste_copy(&mut target, &[B, A]);
    let restored = loaded(&target);
    for (old, new) in [A, B].into_iter().zip(plan.new_root_ids) {
        let before = source.nodes().get(old).unwrap();
        let after = restored.nodes().get(new).unwrap();
        assert_ne!(old, new);
        assert_eq!(after.kind, before.kind);
        assert_eq!(after.attributes, before.attributes);
        if old == A {
            assert_eq!(after.kind, NOTE_KIND);
            assert!(is_composite(after));
            assert_eq!(blocks_of(after).unwrap().searchable_text(), "正文");
        } else {
            assert_eq!(after.kind, SIMPLE_NOTE_KIND);
            assert!(!is_composite(after));
            assert!(blocks_of(after).is_none());
        }
    }
}

#[test]
fn unsupported_payloads_pass_through_copy_binary_and_sync_without_typed_edits() {
    let mut registry = PluginRegistry::new();
    registry
        .register_unique(Box::new(Extension("note", NOTE_KIND, "edit")))
        .unwrap();
    for raw in [
        r#"{ "version": 99, "blocks": [] }"#,
        r#"{"version":2,"blocks":[],"future":{"fields":[42]}}"#,
        r#"{"version":2,"blocks":[{"id":"01890000-0000-7000-8000-000000000001","kind":"paragraph","text":"unknown","future":1}]}"#,
    ] {
        let mut canvas = doc();
        commit(
            &mut canvas,
            vec![note(A, NOTE_KIND), attr(A, BLOCKS_KEY, raw)],
        )
        .unwrap();
        let plan = paste_copy(&mut canvas, &[A]);
        let restored = loaded(&canvas);
        let mut peer = Document::new(canvas.id);
        peer.apply_changes(&restored.changes_since(None)).unwrap();
        for doc in [&restored, &peer] {
            for id in [A, plan.new_root_ids[0]] {
                let node = doc.nodes().get(id).unwrap();
                assert!(blocks_of(node).is_none());
                assert!(registry.editable_payload::<CompositeBlocks>(node).is_none());
                assert_eq!(node.attributes.get(BLOCKS_KEY).unwrap().as_str(), Some(raw));
            }
        }
    }
}
