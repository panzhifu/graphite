//! Core capability self-check example.
//! Run with: cargo run -p graphite-company --example company_core_self_check

use pg_config::ConfigStore;
use pg_model::{
    Action, ActorId, AttrValue, Attributes, Color, Command, ComponentSchema, Decision, Document,
    DocumentId, EventId, KindId, NodeId, NodeView, Plugin, PluginRegistry, Point2D, Policy,
    Principal, PrincipalKind, Rect, RenderDescriptor, ResolvedCommand, Revision, Size2D,
    Transaction, TransactionId, Transform2D,
};
use pg_storage::DocumentStore;

fn main() {
    let config_store = pg_config::FileConfigStore::with_default_directory();
    let config = config_store.load().unwrap_or_else(|error| {
        eprintln!("failed to load application config: {error}");
        pg_config::AppConfig::default()
    });
    let log_config = pg_log::LogConfig {
        directory: std::path::PathBuf::from(&config.log.directory),
        file_name: config.log.file_name.clone(),
        max_bytes: config.log.max_bytes,
        max_archives: config.log.max_archives,
        level: pg_log::LevelFilter::parse_level(&config.log.level),
    };
    let logger = match pg_log::init(&log_config) {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("failed to initialize logger: {error}");
            return;
        }
    };
    log::info!(target: "graphite", "core self-check started ({} log entries so far)", logger.current_seq());

    fn cmd(tx: TransactionId, actor: ActorId, seq: u64, payload: ResolvedCommand) -> Command {
        Command::new(
            EventId::new(),
            tx,
            actor,
            Revision::new(seq, actor),
            vec![],
            payload,
        )
    }

    let mut doc = Document::new(DocumentId::new());

    let actor = ActorId::from_u128(1);
    doc.set_local_actor(actor);

    let mut principal = Principal::new(actor, PrincipalKind::Agent);
    principal
        .attributes
        .insert("role", AttrValue::Str("builder".into()));
    doc.register_principal(principal);
    doc.policies_mut().add(Policy {
        id: "builder-all".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Read, Action::Write, Action::Delete],
    });

    let root = NodeId::from_u128(10);
    let child = NodeId::from_u128(11);
    let tx = TransactionId::from_u128(100);
    doc.commit(Transaction::new(
        tx,
        actor,
        vec![
            cmd(
                tx,
                actor,
                1,
                ResolvedCommand::AddNode {
                    id: root,
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(0.0, 0.0, 200.0, 120.0),
                },
            ),
            cmd(
                tx,
                actor,
                2,
                ResolvedCommand::AddNode {
                    id: child,
                    kind: KindId::from_u128(1),
                    parent: Some(root),
                    position: 0,
                    transform: Transform2D::at(20.0, 20.0, 60.0, 40.0),
                },
            ),
        ],
    ))
    .expect("seed transaction should commit");

    log::info!(target: "graphite",
        "nodes: {}, roots: {}, events: {}",
        doc.nodes().len(),
        doc.roots().len(),
        doc.event_log().len()
    );
    log::info!(target: "graphite", "descendants of root: {:?}", doc.query_descendants(root));

    let viewport = Rect::new(
        Point2D::from_f64(-50.0, -50.0),
        Size2D::from_f64(400.0, 400.0),
    );
    log::info!(target: "graphite", "nodes in viewport: {:?}", doc.query_rect(viewport));

    let move_tx = TransactionId::from_u128(101);
    doc.commit(Transaction::new(
        move_tx,
        actor,
        vec![cmd(
            move_tx,
            actor,
            3,
            ResolvedCommand::SetTransform {
                id: root,
                transform: Transform2D::at(100.0, 80.0, 200.0, 120.0),
            },
        )],
    ))
    .expect("move transaction should commit");

    log::info!(target: "graphite",
        "root after move: {:?}",
        doc.spatial().bounds_of(root).map(|b| b.rect)
    );

    doc.undo_last().expect("undo should succeed");
    log::info!(target: "graphite",
        "root after undo: {:?}",
        doc.spatial().bounds_of(root).map(|b| b.rect)
    );

    log::info!(target: "graphite",
        "can write root: {:?}",
        doc.can(
            &Principal::new(actor, PrincipalKind::Agent),
            Action::Write,
            root,
        )
    );

    let binary = doc
        .to_binary()
        .expect("binary serialization should succeed");
    let restored = Document::from_binary(&binary).expect("binary deserialization should succeed");
    log::info!(target: "graphite",
        "binary document: {} bytes, {} nodes restored",
        binary.len(),
        restored.nodes().len()
    );

    let add_tx = TransactionId::from_u128(102);
    doc.commit(Transaction::new(
        add_tx,
        actor,
        vec![cmd(
            add_tx,
            actor,
            4,
            ResolvedCommand::SetAttribute {
                target: pg_model::AttributeTarget::Node(root),
                key: "synced".into(),
                value: AttrValue::Bool(true),
            },
        )],
    ))
    .expect("attribute transaction should commit");

    let mut peer = Document::from_binary(&binary).expect("peer load should succeed");
    peer.set_local_actor(ActorId::from_u128(2));
    let changes = doc.changes_since(None);
    let applied = peer.apply_changes(&changes).expect("sync should succeed");
    log::info!(target: "graphite", "remote peer applied {} new events", applied);
    log::info!(target: "graphite",
        "peer sees synced attribute: {:?}",
        peer.nodes()
            .get(root)
            .and_then(|node| node.attributes.get("synced"))
    );

    struct DemoPlugin;
    impl Plugin for DemoPlugin {
        fn id(&self) -> &str {
            "demo"
        }
        fn node_kinds(&self) -> Vec<KindId> {
            vec![KindId::from_u128(1)]
        }
        fn component_schemas(&self) -> Vec<ComponentSchema> {
            vec![]
        }
        fn render(&self, _view: &NodeView) -> Option<RenderDescriptor> {
            Some(RenderDescriptor::Rect {
                corner_radius: 4,
                fill: Some(Color::rgba(30, 60, 90, 255)),
                stroke: None,
            })
        }
    }
    let mut plugins = PluginRegistry::new();
    plugins.register(Box::new(DemoPlugin));
    let view = NodeView {
        id: root,
        kind: KindId::from_u128(1),
        transform: Transform2D::identity(),
        hidden: false,
        locked: false,
        attributes: Attributes::new(),
        components: vec![],
        tags: Vec::new(),
        content: Default::default(),
    };
    log::info!(target: "graphite", "render descriptor: {:?}", plugins.render(&view));

    let text_tx = TransactionId::from_u128(103);
    let text_ops =
        pg_model::TextBuffer::new().insert_ops("Hello Graphite", None, Revision::new(5, actor));
    doc.commit(Transaction::new(
        text_tx,
        actor,
        vec![cmd(
            text_tx,
            actor,
            5,
            ResolvedCommand::EditText {
                node: root,
                ops: text_ops,
            },
        )],
    ))
    .expect("text transaction should commit");
    log::info!(target: "graphite", "text on root: {:?}", doc.text_of(root));

    let storage_root = std::env::temp_dir().join("graphite-demo-storage");
    let mut store = pg_storage::FileSystemStore::new(&storage_root);
    let mut cloud = pg_storage::InMemoryCloud::new();
    let report = pg_storage::SyncEngine::new(&mut store)
        .synchronize(&mut doc, &mut cloud)
        .expect("sync should succeed");
    log::info!(target: "graphite", "sync report: {:?}", report);
    log::info!(target: "graphite",
        "stored documents: {:?}",
        store.list().expect("list should succeed")
    );
    let _ = std::fs::remove_dir_all(&storage_root);

    let history = pg_history::DocumentHistory::new();
    let gpui_tx = TransactionId::from_u128(104);
    history
        .record(
            &mut doc,
            Transaction::new(
                gpui_tx,
                actor,
                vec![cmd(
                    gpui_tx,
                    actor,
                    6,
                    ResolvedCommand::SetTransform {
                        id: root,
                        transform: Transform2D::at(300.0, 400.0, 200.0, 120.0),
                    },
                )],
            ),
        )
        .expect("history record should succeed");
    log::info!(target: "graphite",
        "after global-history move: {:?}",
        doc.spatial()
            .bounds_of(root)
            .map(|bounds| bounds.rect.origin)
    );
    history.undo(&mut doc);
    log::info!(target: "graphite",
        "after global-history undo: {:?}, can redo: {}",
        doc.spatial()
            .bounds_of(root)
            .map(|bounds| bounds.rect.origin),
        history.can_redo(&doc)
    );
    history.redo(&mut doc);
    log::info!(target: "graphite",
        "after global-history redo: {:?}",
        doc.spatial()
            .bounds_of(root)
            .map(|bounds| bounds.rect.origin)
    );

    let engine_tx = TransactionId::from_u128(105);
    let mut registry = PluginRegistry::new();
    registry.register(Box::new(DemoPlugin));
    let mut engine =
        pg_model::CommandEngine::with_plugins(doc.clone(), std::sync::Arc::new(registry));
    engine
        .submit(Transaction::new(
            engine_tx,
            actor,
            vec![cmd(
                engine_tx,
                actor,
                7,
                ResolvedCommand::SetTransform {
                    id: root,
                    transform: Transform2D::at(1.0, 2.0, 200.0, 120.0),
                },
            )],
        ))
        .expect("engine submit should pass plugin validation");
    let mut engine_plugins = PluginRegistry::new();
    engine_plugins.register(Box::new(DemoPlugin));
    let tree = pg_model::build_render_tree(engine.document(), &engine_plugins);
    log::info!(target: "graphite",
        "render tree: {} nodes, first descriptor: {:?}",
        tree.len(),
        tree.nodes.first().map(|node| &node.descriptor)
    );

    let wasm_descriptor = pg_model::RenderDescriptor::Rect {
        corner_radius: 3,
        fill: Some(pg_model::Color::rgba(200, 100, 50, 255)),
        stroke: None,
    };
    let payload = bincode::serialize(&wasm_descriptor).unwrap();
    let escaped = payload
        .iter()
        .map(|byte| format!("\\{byte:02x}"))
        .collect::<String>();
    let wat = format!(
        r#"
        (module
          (memory (export "memory") 2)
          (data (i32.const 1024) "{escaped}")
          (func (export "alloc") (param i32) (result i32) i32.const 2048)
          (func (export "render") (param i32 i32) (result i32)
            (memory.copy (i32.const 2048) (i32.const 1024) (i32.const {}))
            i32.const {}))
        "#,
        payload.len() as i32,
        payload.len() as i32,
    );
    let wasm_plugin = pg_wasm::WasmPlugin::from_wat("wasm-shape", &wat, vec![KindId::from_u128(1)])
        .expect("wasm plugin should load");
    let mut wasm_plugins = PluginRegistry::new();
    wasm_plugins.register(Box::new(wasm_plugin));
    let wasm_tree = pg_model::build_render_tree(engine.document(), &wasm_plugins);
    log::info!(target: "graphite",
        "wasm plugin render tree: {} nodes, descriptor: {:?}",
        wasm_tree.len(),
        wasm_tree.nodes.first().map(|node| &node.descriptor)
    );

    use pg_shortcuts::{ActionId, Chord, ContextId, KeyCombo, Keymap, Resolver, actions, contexts};
    use std::str::FromStr;
    use std::time::Duration;

    let mut keymap = Keymap::default_keymap();
    log::info!(target: "graphite", "default keymap: {} bindings", keymap.bindings().len());

    let global = ContextId::new(contexts::GLOBAL);
    let mut resolver = Resolver::with_default_clock(&keymap, Duration::from_secs(1));
    let save = resolver.feed(KeyCombo::from_str("Ctrl+S").unwrap(), &global);
    log::info!(target: "graphite", "Ctrl+S resolves to: {save:?}");

    let mut chord_resolver = Resolver::with_default_clock(&keymap, Duration::from_secs(1));
    let first = chord_resolver.feed(KeyCombo::from_str("Ctrl+K").unwrap(), &global);
    let second = chord_resolver.feed(KeyCombo::from_str("Ctrl+S").unwrap(), &global);
    log::info!(target: "graphite", "Ctrl+K then Ctrl+S: {first:?} -> {second:?}");

    keymap
        .bind(
            Chord::from_str("Ctrl+Shift+S").unwrap(),
            ActionId::new(actions::SAVE),
            global.clone(),
        )
        .expect("rebinding should succeed");
    let rebound = keymap
        .bindings_for(&ActionId::new(actions::SAVE))
        .iter()
        .map(|binding| binding.chord.to_string())
        .collect::<Vec<_>>();
    log::info!(target: "graphite", "save shortcuts after rebind: {rebound:?}");

    let conflict = keymap.bind(
        Chord::from_str("Ctrl+Shift+S").unwrap(),
        ActionId::new(actions::SAVE_AS),
        global.clone(),
    );
    log::info!(target: "graphite", "conflicting bind rejected: {}", conflict.is_err());

    use pg_interaction::{Selection, ToolState, commands_for_action};
    let mut selection = Selection::new();
    let mut tool = ToolState::new();
    let hit = pg_model::Point2D::from_f64(1.0, 2.0);
    tool.pointer_down(engine.document(), &mut selection, hit, false);
    log::info!(target: "graphite", "selected after click: {:?}", selection.to_vec());

    let mut seq = 10u64;
    let delete_tx = TransactionId::from_u128(106);
    let delete_commands = commands_for_action(
        "canvas.delete",
        engine.document(),
        &selection,
        actor,
        delete_tx,
        &mut seq,
    )
    .unwrap();
    let nodes_before = engine.document().nodes().len();
    engine
        .submit(Transaction::new(delete_tx, actor, delete_commands))
        .expect("delete should pass plugin validation");
    log::info!(target: "graphite",
        "nodes before/after delete: {} -> {}",
        nodes_before,
        engine.document().nodes().len()
    );

    let app_error = pg_error::AppError::new(
        pg_error::ErrorCode::UnknownNode,
        "node not found during demo validation",
    )
    .context("validating selection for delete")
    .with_source(std::io::Error::other("stale node id"));
    log::info!(target: "graphite", "error chain: {}", app_error.chain().join(" -> "));
    pg_log::log_error(&app_error);

    let errors = logger.errors();
    log::info!(target: "graphite", "error log entries in ring buffer: {}", errors.len());
    for entry in errors.iter().take(3) {
        log::info!(target: "graphite", "  #{} [{}] {}: {}", entry.seq, entry.level, entry.target, entry.message);
    }
    pg_log::flush();

    let mut camera = pg_model::Camera::default();
    let screen = pg_model::Size2D::from_f64(800.0, 600.0);
    let cursor = pg_model::Point2D::from_f64(640.0, 120.0);
    let world_before = camera.screen_to_world(cursor, screen);
    camera.zoom_at_screen(cursor, pg_model::Fixed::from_f64(1.5), screen);
    let world_after = camera.screen_to_world(cursor, screen);
    log::info!(target: "graphite", "camera zoom: scale={}, cursor world stable: {}",
        camera.scale.to_f64(),
        (world_before.x.to_f64() - world_after.x.to_f64()).abs() < 1e-4
    );

    let visible = camera.visible_world_rect(screen);
    let camera_tree =
        pg_model::build_render_tree_for_camera(engine.document(), &engine_plugins, &camera, screen);
    log::info!(target: "graphite", "camera render tree: {} nodes visible in world rect {:?}, first screen bounds: {:?}",
        camera_tree.len(), visible,
        camera_tree.nodes.first().and_then(|node| node.screen_bounds)
    );

    let mut hand = pg_interaction::ToolState::new();
    hand.set_tool(pg_interaction::ToolKind::Hand);
    let mut dummy_selection = pg_interaction::Selection::new();
    hand.pointer_down(
        engine.document(),
        &mut dummy_selection,
        pg_model::Point2D::from_f64(100.0, 100.0),
        false,
    );
    hand.pointer_move(pg_model::Point2D::from_f64(150.0, 80.0));
    if let pg_interaction::ToolOutcome::CameraPan(delta) = hand.pointer_up(
        engine.document(),
        &mut dummy_selection,
        pg_model::Point2D::from_f64(150.0, 80.0),
        actor,
        TransactionId::from_u128(200),
        &mut 0,
    ) {
        camera.pan_by_screen_delta(delta);
        log::info!(target: "graphite", "camera after hand pan: center=({},{})",
            camera.center.x.to_f64(), camera.center.y.to_f64());
    }

    let reason = bincode::serialize(&"wasm policy: writes disabled".to_string()).unwrap();
    let escaped = reason
        .iter()
        .map(|byte| format!("\\{byte:02x}"))
        .collect::<String>();
    let wat = format!(
        r#"
        (module
          (memory (export "memory") 2)
          (data (i32.const 4096) "{escaped}")
          (func (export "alloc") (param i32) (result i32) i32.const 2048)
          (func (export "validate") (param i32 i32) (result i32)
            (memory.copy (i32.const 2048) (i32.const 4096) (i32.const {}))
            i32.const {}))
        "#,
        reason.len() as i32,
        reason.len() as i32,
    );
    let wasm_validator = pg_wasm::WasmPlugin::from_wat("wasm-validator", &wat, vec![]).unwrap();
    let mut wasm_registry = PluginRegistry::new();
    wasm_registry.register(Box::new(wasm_validator));
    let mut wasm_engine =
        pg_model::CommandEngine::with_plugins(doc.clone(), std::sync::Arc::new(wasm_registry));
    let deny_tx = TransactionId::from_u128(201);
    let deny_result = wasm_engine.submit(Transaction::new(
        deny_tx,
        actor,
        vec![cmd(
            deny_tx,
            actor,
            20,
            ResolvedCommand::SetTransform {
                id: root,
                transform: Transform2D::at(0.0, 0.0, 1.0, 1.0),
            },
        )],
    ));
    log::info!(target: "graphite", "wasm plugin rejected command: {}", deny_result.is_err());
    if let Err(pg_model::EngineError::Plugin(validation)) = deny_result {
        log::info!(target: "graphite", "wasm validation reason: {}", validation.reason);
    }

    // Unified action dispatch: shortcut ActionId -> declarative outcome -> host execution.
    let mut action_selection = Selection::new();
    let mut seq = 0u64;
    let action_ids = [
        pg_shortcuts::actions::UNDO,
        pg_shortcuts::actions::ZOOM_IN,
        pg_shortcuts::actions::SELECT_ALL,
        pg_shortcuts::actions::SAVE,
    ];
    for (index, action_id) in action_ids.iter().enumerate() {
        let outcome = pg_interaction::dispatch_action(
            action_id,
            engine.document(),
            &action_selection,
            actor,
            TransactionId::from_u128(300 + index as u128),
            &mut seq,
        )
        .unwrap();
        match outcome {
            pg_interaction::ActionOutcome::Undo => {
                log::info!(target: "graphite", "action {action_id}: undo dispatched (history would pop one transaction)");
            }
            pg_interaction::ActionOutcome::Redo => {
                log::info!(target: "graphite", "action {action_id}: redo dispatched");
            }
            pg_interaction::ActionOutcome::Zoom(factor) => {
                camera.zoom_at_screen(
                    pg_model::Point2D::from_f64(400.0, 300.0),
                    factor,
                    pg_model::Size2D::from_f64(800.0, 600.0),
                );
                log::info!(target: "graphite", "action {action_id}: camera scale now {}", camera.scale.to_f64());
            }
            pg_interaction::ActionOutcome::SetSelection(ids) => {
                action_selection.set(ids);
                log::info!(target: "graphite", "action {action_id}: selected {} nodes", action_selection.len());
            }
            pg_interaction::ActionOutcome::Save | pg_interaction::ActionOutcome::SaveAs => {
                log::info!(target: "graphite", "action {action_id}: persist document to storage");
            }
            pg_interaction::ActionOutcome::Commands(commands)
            | pg_interaction::ActionOutcome::CommandsAndSelection { commands, .. } => {
                log::info!(target: "graphite", "action {action_id}: {} commands to commit", commands.len());
            }
            pg_interaction::ActionOutcome::None => {}
        }
    }
    pg_log::flush();
}
