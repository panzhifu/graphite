//! Manual artifact check for the P2 dataflow work.
//! Run with: cargo run -p pg-dataflow --example execution_artifact

use pg_dataflow::{
    DataflowEngine, ExecutionContext, ExecutionError, ExecutorRegistry, NodeExecutor,
};
use pg_model::{
    Action, ActorId, AttrValue, Attributes, Command, DataValue, Decision, Document, DocumentId,
    EventId, KindId, NodeId, Policy, Port, PortDirection, PortValues, Principal, PrincipalKind,
    ResolvedCommand, Revision, Transaction, TransactionId, Transform2D,
};

struct Double;
impl NodeExecutor for Double {
    fn execute(&self, context: &ExecutionContext<'_>) -> Result<PortValues, String> {
        let mut out = PortValues::new();
        let value = context
            .inputs
            .get("in")
            .and_then(|v| match v {
                DataValue::Int(n) => Some(*n),
                _ => None,
            })
            .ok_or_else(|| "expected int input".to_string())?;
        out.insert("out", DataValue::Int(value * 2));
        Ok(out)
    }
}

const ACTOR: u128 = 42;

fn commit(document: &mut Document, payload: ResolvedCommand, seq: u64) {
    let actor = ActorId::from_u128(ACTOR);
    let tx = TransactionId::from_u128(u128::from(seq) + 1000);
    let command = Command::new(
        EventId::new(),
        tx,
        actor,
        Revision::new(seq, actor),
        vec![],
        payload,
    );
    document
        .commit(Transaction::new(tx, actor, vec![command]))
        .expect("setup command");
}

fn main() {
    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(ACTOR);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "allow".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write],
    });

    let ports = || {
        let mut input = Port::new("in", PortDirection::Input, "int");
        input.default_value = Some("21".into());
        vec![input, Port::new("out", PortDirection::Output, "int")]
    };
    let a = NodeId::from_u128(1);
    let b = NodeId::from_u128(2);
    for (index, id) in [a, b].into_iter().enumerate() {
        commit(
            &mut document,
            ResolvedCommand::AddNode {
                id,
                kind: KindId::from_u128(5),
                parent: None,
                position: 0,
                transform: Transform2D::identity(),
            },
            index as u64,
        );
        commit(
            &mut document,
            ResolvedCommand::set_ports(id, ports()),
            10 + index as u64,
        );
    }
    commit(
        &mut document,
        pg_model::ResolvedCommand::ConnectPorts {
            id: pg_model::EdgeId::from_u128(3),
            kind: KindId::from_u128(9),
            connection: pg_model::Connection {
                source: pg_model::Endpoint::new(a, "out"),
                target: pg_model::Endpoint::new(b, "in"),
            },
        },
        20,
    );

    let mut registry = ExecutorRegistry::new();
    registry
        .register(KindId::from_u128(5), Box::new(Double))
        .expect("register");
    let report = DataflowEngine::new()
        .execute(&document, &registry)
        .expect("execute");

    assert_eq!(report.values[&b].get("in"), Some(&DataValue::Int(42)));
    assert_eq!(report.values[&b].get("out"), Some(&DataValue::Int(84)));
    println!("execution order: {:?}", report.order);
    for (node, values) in &report.values {
        println!("node {node}: {:?}", values);
    }
    println!("command count: {}", report.commands.len());
    println!(
        "commands bincode (first 24 bytes): {:?}",
        &bincode::serialize(&report.commands).unwrap()[..24]
    );

    // Prove the commands write through the real command path and undo cleanly.
    let tx = TransactionId::from_u128(9999);
    let commands: Vec<Command> = report
        .commands
        .iter()
        .enumerate()
        .map(|(i, payload)| {
            Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(i as u64 + 100, actor),
                vec![],
                payload.clone(),
            )
        })
        .collect();
    document
        .commit(Transaction::new(tx, actor, commands))
        .expect("write results through command path");
    let value = document.port_values(b).and_then(|v| v.get("in"));
    assert_eq!(value, Some(&DataValue::Int(42)));
    println!("after write, b.in = {value:?}");
    document.undo(tx).expect("undo");
    assert!(document.port_values(b).is_none());
    println!("after undo, b.in = {:?}", document.port_values(b));

    let cycle_error = DataflowEngine::new()
        .execute(&document_with_cycle(), &registry)
        .unwrap_err();
    assert!(matches!(cycle_error, ExecutionError::Cycle(_)));
    println!("cycle detection: {cycle_error}");
}

fn document_with_cycle() -> Document {
    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(ACTOR);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "allow".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write],
    });
    let a = NodeId::from_u128(1);
    let b = NodeId::from_u128(2);
    for (index, id) in [a, b].into_iter().enumerate() {
        commit(
            &mut document,
            ResolvedCommand::AddNode {
                id,
                kind: KindId::from_u128(5),
                parent: None,
                position: 0,
                transform: Transform2D::identity(),
            },
            index as u64,
        );
    }
    for (index, (from, to)) in [(a, b), (b, a)].into_iter().enumerate() {
        commit(
            &mut document,
            ResolvedCommand::ConnectPorts {
                id: pg_model::EdgeId::from_u128(10 + index as u128),
                kind: KindId::from_u128(9),
                connection: pg_model::Connection {
                    source: pg_model::Endpoint::new(from, "out"),
                    target: pg_model::Endpoint::new(to, "in"),
                },
            },
            20 + index as u64,
        );
    }
    document
}
