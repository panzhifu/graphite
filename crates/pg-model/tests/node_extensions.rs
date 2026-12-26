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

fn params() -> PasteParams {
    PasteParams {
        actor: ACTOR,
        target_center: Point2D::ORIGIN,
        transaction: TransactionId::new(),
    }
}

#[test]
fn opaque_copy_preserves_unknown_bytes_flags_and_references() {
    let mut source = doc();
    let content = NodeContent::new(u32::MAX, vec![0xff, 0, 0x80]);
    let bits = NodeFlags::LOCKED.bits() | 1 << 10;
    commit(
        &mut source,
        vec![
            add(A, None),
            add(B, Some(A)),
            flag(bits),
            attr(A, "generic", "value"),
            set(A, 0, content.clone()),
            set(B, 0, NodeContent::new(7, vec![])),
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
    let plan = paste_copy(&mut target, &[A]);
    let x = plan.new_root_ids[0];
    let node = target.nodes().get(x).unwrap();
    let y = node.children[0];
    assert_ne!(x, A);
    assert_ne!(y, B);
    assert_eq!(node.flags.bits(), bits);
    assert_eq!(node.kind, KIND);
    assert_eq!(node.content, content);
    assert_eq!(node.attributes, source.nodes().get(A).unwrap().attributes);
    assert_eq!(
        target.nodes().get(y).unwrap().content,
        NodeContent::new(7, vec![])
    );
    assert!(target.has_plain_edge(x, y));
    assert!(!target.has_plain_edge(A, y));
    let v = target.version_of(x);
    commit(&mut target, vec![set(x, v, NodeContent::default())]).unwrap();
    assert_eq!(target.nodes().get(A).unwrap().content, content);
    commit(&mut target, vec![ResolvedCommand::RemoveNode { id: x }]).unwrap();
    target.undo_via_manager().unwrap();
    assert_eq!(target.nodes().get(x).unwrap().children, vec![y]);
    assert!(target.has_plain_edge(x, y));
    let restored = loaded(&target);
    let mut peer = Document::new(restored.id);
    peer.apply_changes(&restored.changes_since(None)).unwrap();
    assert_eq!(peer.nodes(), restored.nodes());
}

fn set(id: NodeId, expected_version: u64, content: NodeContent) -> ResolvedCommand {
    ResolvedCommand::SetNodeContent {
        id,
        expected_version,
        content,
    }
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
    let reference = B.get().as_bytes().to_vec();
    let content =
        |body: &str| NodeContent::new(3, [reference.as_slice(), body.as_bytes()].concat());
    commit(
        &mut canvas,
        vec![
            add(B, None),
            add(A, Some(B)),
            add(outside, None),
            set(B, 0, content("parent")),
            set(A, 0, content("child")),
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
        let raw = &restored.nodes().get(id).unwrap().content;
        assert_eq!(raw, &content(body));
        assert_eq!(&raw.data[..16], reference);
    }
    canvas.undo_last().unwrap();
    assert_eq!(canvas.nodes().len(), 3);
    assert!(canvas.has_plain_edge(A, outside));
    canvas.redo_via_manager().unwrap();
    assert!(canvas.has_plain_edge(child, parent));
}

#[test]
fn content_commit_checks_version_and_permissions_before_noop_and_notifies_once() {
    let mut d = doc();
    commit(&mut d, vec![add(A, None)]).unwrap();
    let data = NodeContent::new(42, vec![0xff, 0, 128]);
    let before = d.clone();
    assert!(matches!(
        commit(&mut d, vec![flag(1), set(A, 0, data.clone())]),
        Err(Conflict::VersionMismatch { actual: 1, .. })
    ));
    assert_eq!(d, before);
    assert!(commit(&mut d, vec![set(B, 0, data.clone())]).is_err());
    assert_eq!(d, before);
    let tx = TransactionId::new();
    let cmd = |payload| {
        Command::new(
            EventId::new(),
            tx,
            ACTOR,
            Revision::new(2, ACTOR),
            vec![],
            payload,
        )
    };
    let mut e = CommandEngine::new(d);
    e.submit(Transaction::new(
        tx,
        ACTOR,
        vec![cmd(set(A, 1, data.clone())), cmd(set(A, 1, data.clone()))],
    ))
    .unwrap();
    let pending = e.drain_pending_edits();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].transaction.commands.len(), 1);
    assert_eq!(e.version_of(A), 2);
    assert_eq!(e.state_version(), 2);
    assert_eq!(e.change_count(), 2);
    let event = &e.event_log().entries()[1];
    assert_eq!(event.payload, set(A, 1, data.clone()));
    assert_eq!(
        event.inverse,
        InverseOp::SetNodeContent {
            id: A,
            old: NodeContent::default()
        }
    );
    let before = e.document().clone();
    e.submit(Transaction::new(
        tx,
        ACTOR,
        vec![cmd(set(A, 2, data.clone()))],
    ))
    .unwrap();
    assert!(e.drain_pending_edits().is_empty());
    assert_eq!(*e.document(), before);
    assert!(
        e.submit(Transaction::new(
            tx,
            ACTOR,
            vec![cmd(set(A, 1, data.clone()))]
        ))
        .is_err()
    );
    e.policies_mut().add(Policy {
        id: "deny".into(),
        effect: Decision::Deny,
        actor: Attributes::new(),
        resource: Attributes::new(),
        actions: vec![Action::Write],
    });
    assert!(
        e.submit(Transaction::new(tx, ACTOR, vec![cmd(set(A, 2, data))]))
            .is_err()
    );
    assert_eq!(e.version_of(A), 2);
}

#[test]
fn content_repeated_undo_redo_and_same_value_keep_redo_and_replay() {
    let mut d = doc();
    let one = NodeContent::new(1, vec![255]);
    let two = NodeContent::new(2, vec![255]);
    commit(&mut d, vec![add(A, None), set(A, 0, one.clone())]).unwrap();
    commit(&mut d, vec![set(A, 2, two.clone())]).unwrap();
    commit(&mut d, vec![set(A, 3, NodeContent::default())]).unwrap();
    for _ in 0..2 {
        d.undo_last().unwrap();
        assert_eq!(d.nodes().get(A).unwrap().content, two);
        d.undo_last().unwrap();
        assert_eq!(d.nodes().get(A).unwrap().content, one);
        let v = d.version_of(A);
        commit(&mut d, vec![set(A, v, one.clone())]).unwrap();
        assert!(d.undo_manager().can_redo());
        d.redo_via_manager().unwrap();
        assert_eq!(d.nodes().get(A).unwrap().content, two);
        d.redo_via_manager().unwrap();
        assert_eq!(d.nodes().get(A).unwrap().content, NodeContent::default());
        assert_eq!(d.version_of(A), v + 2);
    }
    let restored = loaded(&d);
    assert_eq!(d.snapshot(), restored.snapshot());
    let mut peer = Document::new(d.id);
    let wire = serde_json::to_vec(&d.changes_since(None)).unwrap();
    let delta: ChangeSet = serde_json::from_slice(&wire).unwrap();
    peer.apply_changes(&delta).unwrap();
    assert_eq!(peer.apply_changes(&delta).unwrap(), 0);
    assert_eq!(peer.nodes(), d.nodes());
    assert_eq!(peer.version_of(A), d.version_of(A));
    assert_eq!(peer.event_log(), d.event_log());
}

#[test]
fn concurrent_content_converges_after_reverse_delivery_reopen_and_duplicate_replay() {
    let mut base = doc();
    let other = ActorId::from_u128(8);
    base.register_principal(Principal::new(other, PrincipalKind::User));
    commit(&mut base, vec![add(A, None)]).unwrap();
    let vv = base.version_vector().clone();
    let mut left = base.clone();
    let mut right = base.clone();
    right.set_local_actor(other);
    let winner = NodeContent::new(1, vec![0, 255]);
    commit(&mut left, vec![set(A, 1, NodeContent::new(99, vec![1]))]).unwrap();
    let tx = TransactionId::new();
    right
        .commit_silent(Transaction::new(
            tx,
            other,
            vec![Command::new(
                EventId::new(),
                tx,
                other,
                Revision::new(2, other),
                vec![],
                set(A, 1, winner.clone()),
            )],
        ))
        .unwrap();
    let a = left.changes_since_vv(&vv);
    let b = right.changes_since_vv(&vv);
    left.apply_changes(&b).unwrap();
    right.apply_changes(&a).unwrap();
    assert_eq!(left.snapshot(), right.snapshot());
    let before = left.clone();
    assert!(left.undo_last().is_err());
    assert_eq!(left, before);
    for [first, second] in [[&a, &b], [&b, &a]] {
        let mut peer = Document::new(base.id);
        assert_eq!(peer.apply_changes(first).unwrap(), 0);
        peer.apply_changes(&base.changes_since(None)).unwrap();
        let mut peer = loaded(&peer);
        peer.apply_changes(second).unwrap();
        assert_eq!(peer.apply_changes(first).unwrap(), 0);
        assert_eq!(peer.nodes().get(A).unwrap().content, winner);
        assert_eq!(peer.version_of(A), 3);
        assert_eq!(peer.event_log(), left.event_log());
        assert_eq!(peer.oplog(), left.oplog());
    }
}

#[test]
fn reference_only_copy_and_cascade_restore_retain_bytes_without_cloning_assets() {
    let mut d = doc();
    let reference = NodeContent::new(1, A.get().as_bytes().to_vec());
    commit(
        &mut d,
        vec![add(A, None), add(B, Some(A)), set(B, 0, reference.clone())],
    )
    .unwrap();
    let assets = d.assets().clone();
    let copy = paste_copy(&mut d, &[B]).new_root_ids[0];
    assert_ne!(copy, B);
    assert_eq!(d.nodes().get(copy).unwrap().content, reference);
    assert_eq!(d.assets(), &assets);
    let version = d.version_of(B);
    commit(
        &mut d,
        vec![
            set(B, version, NodeContent::default()),
            ResolvedCommand::RemoveNode { id: A },
        ],
    )
    .unwrap();
    d.undo_last().unwrap();
    assert_eq!(d.nodes().get(B).unwrap().content, reference);
    assert_eq!(loaded(&d).nodes(), d.nodes());
    d.redo_via_manager().unwrap();
    assert!(!d.nodes().contains(B));
    assert_eq!(d.nodes().get(copy).unwrap().content, reference);
}
