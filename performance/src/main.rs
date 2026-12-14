//! Performance benchmarks for Graphite core crates.
//!
//! Run: cargo run -p pg-bench --release -- [node_count]
//!
//! Results are printed as a table for easy comparison across runs / machines.

use std::time::{Duration, Instant};

use pg_model::{
    Action, ActorId, AttrValue, Attributes, Command, Decision, Document, DocumentId, EventId,
    KindId, NodeId, Policy, Principal, PrincipalKind, ResolvedCommand, Revision, TextBuffer,
    Transaction, TransactionId, Transform2D,
};

struct Benchmark {
    name: &'static str,
    time: Duration,
}

fn measure<F: FnMut()>(runs: u32, mut f: F) -> Duration {
    let start = Instant::now();
    for _ in 0..runs {
        f();
    }
    start.elapsed() / runs
}

fn seeded_document(count: u64) -> Document {
    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    let mut principal = Principal::new(actor, PrincipalKind::Agent);
    principal
        .attributes
        .insert("role", AttrValue::Str("bench".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "allow".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write],
    });

    let tx = TransactionId::from_u128(1);
    let commands: Vec<Command> = (0..count)
        .map(|index| {
            let x = (index % 100) as f64 * 20.0;
            let y = (index / 100) as f64 * 20.0;
            Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(index + 1, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: NodeId::from_u128(index as u128 + 1),
                    kind: KindId::from_u128(1),
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(x, y, 10.0, 10.0),
                },
            )
        })
        .collect();
    document
        .commit(Transaction::new(tx, actor, commands))
        .expect("seed commit");
    document
}

fn main() {
    let count: u64 = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(10_000);
    println!("Graphite benchmarks (node_count={count})");
    println!("{:<28} {:>14}", "benchmark", "avg");

    let document = seeded_document(count);
    let mut results = Vec::new();

    results.push(Benchmark {
        name: "create_nodes_and_commit",
        time: measure(1, || {
            let _ = seeded_document(count);
        }),
    });

    results.push(Benchmark {
        name: "spatial_query_rect",
        time: measure(100, || {
            let rect = pg_model::Rect::new(
                pg_model::Point2D::from_f64(100.0, 100.0),
                pg_model::Size2D::from_f64(500.0, 500.0),
            );
            let _ = document.query_rect(rect);
        }),
    });

    results.push(Benchmark {
        name: "snapshot_binary_round_trip",
        time: measure(3, || {
            let bytes = document.to_binary().expect("serialize");
            let _ = Document::from_binary(&bytes).expect("deserialize");
        }),
    });

    results.push(Benchmark {
        name: "crdt_text_insert_chars",
        time: measure(10, || {
            let mut buffer = TextBuffer::new();
            let _ = buffer.insert_ops(
                "The quick brown fox jumps over the lazy dog. ",
                None,
                Revision::new(1, ActorId::from_u128(1)),
            );
            let _ = buffer.to_string();
        }),
    });

    results.push(Benchmark {
        name: "document_clone_per_frame",
        time: measure(20, || {
            let _ = document.clone();
        }),
    });

    results.push(Benchmark {
        name: "render_tree_camera_build",
        time: measure(20, || {
            let camera = pg_model::Camera::default();
            let plugins = pg_model::PluginRegistry::new();
            let _ = pg_model::build_render_tree_for_camera(
                &document,
                &plugins,
                &camera,
                pg_model::Size2D::from_f64(1280.0, 800.0),
            );
        }),
    });

    results.push(Benchmark {
        name: "collision_static_resolve",
        time: measure(20, || {
            let mut positions = std::collections::BTreeMap::new();
            for (&id, node) in document.nodes().iter().take(1000) {
                positions.insert(pg_model::NodeId::from_u128(id), node.transform);
            }
            let instigators = positions.keys().take(1).copied().collect();
            let _ = pg_model::collision::resolve_collisions(
                positions,
                document.nodes(),
                &instigators,
                Default::default(),
            );
        }),
    });

    results.push(Benchmark {
        name: "undo_redo_last",
        time: measure(1, || {
            let mut doc = seeded_document(100);
            let _ = doc.undo_last();
        }),
    });

    for result in results {
        println!("{:<28} {:>14?}", result.name, result.time);
    }
}
