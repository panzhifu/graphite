use pg_model::{
    Action, ActorId, AttrValue, AttributeTarget, Attributes, Command, Decision, Document,
    DocumentId, EdgeId, EventId, KindId, NodeId, Policy, Principal, PrincipalKind, ResolvedCommand,
    Transaction, TransactionId, Transform2D,
};
use pg_workflow::{
    ExecutionBudget, ExecutionEvent, ExecutionRequest, ExecutionStatus, NodeExecutionContext,
    NodeExecutor, NodeExecutorRegistry, NodeOutcome, StepOutcome, WORKFLOW_BRANCH_KEY,
    WORKFLOW_CONDITION_KEY, WORKFLOW_CONDITION_KIND, WORKFLOW_END_KIND, WORKFLOW_FALSE_NEXT_KEY,
    WORKFLOW_INFO_KIND, WORKFLOW_START_KIND, WORKFLOW_TRUE_NEXT_KEY, WorkflowError, WorkflowHost,
    WorkflowRuntime,
};
use serde_json::{Value, json};

const START: u128 = WORKFLOW_START_KIND;
const STEP: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0002;
const BRANCH: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0003;
const END: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0004;
const LOOP: u128 = 0x9E3A_0000_0000_0000_0000_0000_0000_0005;

struct StepExecutor;

impl NodeExecutor for StepExecutor {
    fn id(&self) -> &str {
        "test.step"
    }

    fn kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(STEP)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        Ok(NodeOutcome::Continue {
            output: json!({"step": ctx.node.id.to_string()}),
            next: Vec::new(),
        })
    }
}

struct BranchExecutor;

impl NodeExecutor for BranchExecutor {
    fn id(&self) -> &str {
        "test.branch"
    }

    fn kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(BRANCH)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        let target = ctx
            .node
            .outgoing
            .last()
            .map(|edge| edge.target)
            .ok_or_else(|| WorkflowError::InvalidRequest {
                reason: "branch node has no outgoing edge".into(),
            })?;
        Ok(NodeOutcome::Branch {
            branch: "else".into(),
            target,
            output: Value::Null,
        })
    }
}

struct EndExecutor;

impl NodeExecutor for EndExecutor {
    fn id(&self) -> &str {
        "test.end"
    }

    fn kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(END)]
    }

    fn execute(&self, _ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        Ok(NodeOutcome::Finish {
            output: json!({"done": true}),
        })
    }
}

struct LoopExecutor;

impl NodeExecutor for LoopExecutor {
    fn id(&self) -> &str {
        "test.loop"
    }

    fn kinds(&self) -> Vec<KindId> {
        vec![KindId::from_u128(LOOP)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        Ok(NodeOutcome::Continue {
            output: Value::Null,
            next: vec![ctx.node.id],
        })
    }
}

fn kind(value: u128) -> KindId {
    KindId::from_u128(value)
}

fn node(id: u128, _node_kind: u128) -> NodeId {
    NodeId::from_u128(id)
}

fn edge(id: u128) -> EdgeId {
    EdgeId::from_u128(id)
}

fn document(nodes: &[(u128, u128)], edges: &[(u128, u128, u128)]) -> Document {
    let actor = ActorId::from_u128(1);
    let mut document = Document::new(DocumentId::from_u128(99));
    let mut principal = Principal::new(actor, PrincipalKind::Agent);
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

    let transaction_id = TransactionId::new();
    let mut commands = Vec::new();
    for (id, node_kind) in nodes {
        commands.push(Command::new(
            EventId::new(),
            transaction_id,
            actor,
            document.revision_for(actor),
            Vec::new(),
            ResolvedCommand::AddNode {
                id: node(*id, 0),
                kind: kind(*node_kind),
                parent: None,
                position: 0,
                transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
            },
        ));
    }
    for (id, source, target) in edges {
        commands.push(Command::new(
            EventId::new(),
            transaction_id,
            actor,
            document.revision_for(actor),
            Vec::new(),
            ResolvedCommand::AddEdge {
                id: edge(*id),
                kind: kind(1),
                source: node(*source, 0),
                target: node(*target, 0),
            },
        ));
    }
    document
        .commit(Transaction::new(transaction_id, actor, commands))
        .expect("workflow test document should commit");
    document
}

#[test]
fn plan_from_document_captures_nodes_and_edges() {
    let document = document(
        &[(1, START), (2, STEP), (3, END)],
        &[(10, 1, 2), (11, 2, 3)],
    );
    let plan = pg_workflow::ExecutionPlan::from_document(&document, node(1, 0)).unwrap();

    assert_eq!(plan.nodes.len(), 3);
    assert_eq!(plan.node(node(1, 0)).unwrap().outgoing.len(), 1);
    assert_eq!(
        plan.node(node(2, 0)).unwrap().outgoing[0].target,
        node(3, 0)
    );
}

#[test]
fn start_executor_follows_edges_to_completion() {
    let document = document(
        &[(1, START), (2, STEP), (3, END)],
        &[(10, 1, 2), (11, 2, 3)],
    );
    let mut registry = NodeExecutorRegistry::with_builtins();
    registry.register(Box::new(StepExecutor)).unwrap();
    registry.register(Box::new(EndExecutor)).unwrap();
    let runtime = WorkflowRuntime::with_executors(registry);

    let mut session = runtime
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: json!({"task": "demo"}),
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap();
    runtime.run_to_completion(&mut session).unwrap();

    assert_eq!(session.run.status, ExecutionStatus::Completed);
    assert_eq!(session.run.steps, 3);
    assert_eq!(session.run.completed.len(), 3);
    assert!(matches!(
        session.run.events.last(),
        Some(ExecutionEvent::RunCompleted { steps: 3, .. })
    ));
}

#[test]
fn branch_executor_uses_explicit_target() {
    let document = document(
        &[(1, START), (2, BRANCH), (3, END), (4, END)],
        &[(1, 1, 2), (2, 2, 3), (3, 2, 4)],
    );
    let mut registry = NodeExecutorRegistry::with_builtins();
    registry.register(Box::new(BranchExecutor)).unwrap();
    registry.register(Box::new(EndExecutor)).unwrap();
    let runtime = WorkflowRuntime::with_executors(registry);

    let mut session = runtime
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: Value::Null,
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap();
    runtime.run_to_completion(&mut session).unwrap();

    let target = node(4, END);
    assert!(session.run.completed.contains(&target));
    assert!(session.run.events.iter().any(|event| matches!(
        event,
        ExecutionEvent::BranchTaken {
            branch,
            target: actual,
            ..
        } if branch == "else" && *actual == target
    )));
}

#[test]
fn missing_executor_fails_run() {
    let document = document(&[(1, START), (2, STEP)], &[(1, 1, 2)]);
    let runtime = WorkflowRuntime::new();

    let mut session = runtime
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: Value::Null,
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap();
    assert_eq!(runtime.step(&mut session).unwrap(), StepOutcome::Advanced);
    let error = runtime.step(&mut session).unwrap_err();

    assert!(matches!(error, WorkflowError::ExecutorNotFound { .. }));
    assert_eq!(session.run.status, ExecutionStatus::Failed);
    assert!(
        session
            .run
            .events
            .iter()
            .any(|event| matches!(event, ExecutionEvent::NodeFailed { .. }))
    );
}

#[test]
fn budget_exceeded_stops_loop() {
    let mut registry = NodeExecutorRegistry::with_builtins();
    registry.register(Box::new(LoopExecutor)).unwrap();
    let runtime = WorkflowRuntime::with_executors(registry);
    let document = document(&[(1, LOOP)], &[]);

    let mut session = runtime
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, LOOP),
                initial_state: Value::Null,
                budget: ExecutionBudget::new(2, 16),
            },
        )
        .unwrap();
    let error = runtime.run_to_completion(&mut session).unwrap_err();

    assert!(matches!(error, WorkflowError::BudgetExceeded { limit: 2 }));
    assert_eq!(session.run.steps, 2);
    assert_eq!(session.run.status, ExecutionStatus::Failed);
}

#[test]
fn unknown_entry_is_rejected() {
    let document = document(&[(1, START)], &[]);
    let runtime = WorkflowRuntime::new();
    let error = runtime
        .start(
            &document,
            ExecutionRequest {
                entry: node(2, START),
                initial_state: Value::Null,
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap_err();

    assert!(matches!(error, WorkflowError::UnknownNode { .. }));
}

#[test]
fn empty_frontier_completes_run() {
    let document = document(&[(1, START)], &[]);
    let runtime = WorkflowRuntime::new();
    let mut session = runtime
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: Value::Null,
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap();

    assert_eq!(runtime.step(&mut session).unwrap(), StepOutcome::Completed);
    assert_eq!(session.run.status, ExecutionStatus::Completed);
    assert_eq!(session.run.completed, vec![node(1, START)]);
}

#[test]
fn registry_rejects_duplicate_kind() {
    let mut registry = NodeExecutorRegistry::new();
    registry.register(Box::new(StepExecutor)).unwrap();
    let error = registry.register(Box::new(StepExecutor)).unwrap_err();
    assert!(matches!(error, WorkflowError::DuplicateExecutor { .. }));
    assert_eq!(registry.len(), 1);

    assert!(registry.executor_for(kind(STEP)).is_some());
    assert!(registry.executor_for(kind(END)).is_none());
    assert!(!registry.is_empty());
}

#[test]
fn host_starts_statuses_and_cancels_runs() {
    let document = document(&[(1, START)], &[]);
    let host = WorkflowHost::default();
    let run_id = host
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: Value::Null,
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap();
    let id = run_id.to_string();

    assert_eq!(host.status(&id).unwrap().status, ExecutionStatus::Running);
    assert!(!host.events(&id, 0).unwrap().is_empty());

    host.cancel(&id).unwrap();
    let state = host.status(&id).unwrap();
    assert_eq!(state.status, ExecutionStatus::Cancelled);
    assert!(
        state
            .events
            .iter()
            .any(|event| matches!(event, ExecutionEvent::RunCancelled { .. }))
    );
}

fn with_node_attrs(mut document: Document, attrs: &[(u128, &str, AttrValue)]) -> Document {
    let actor = ActorId::from_u128(1);
    let transaction_id = TransactionId::new();
    let commands = attrs
        .iter()
        .map(|(id, key, value)| {
            Command::new(
                EventId::new(),
                transaction_id,
                actor,
                document.revision_for(actor),
                Vec::new(),
                ResolvedCommand::SetAttribute {
                    target: AttributeTarget::Node(node(*id, 0)),
                    key: (*key).into(),
                    value: value.clone(),
                },
            )
        })
        .collect();
    document
        .commit(Transaction::new(transaction_id, actor, commands))
        .expect("attribute transaction commits");
    document
}

fn with_edge_attrs(mut document: Document, attrs: &[(u128, &str, AttrValue)]) -> Document {
    let actor = ActorId::from_u128(1);
    let transaction_id = TransactionId::new();
    let commands = attrs
        .iter()
        .map(|(id, key, value)| {
            Command::new(
                EventId::new(),
                transaction_id,
                actor,
                document.revision_for(actor),
                Vec::new(),
                ResolvedCommand::SetAttribute {
                    target: AttributeTarget::Edge(edge(*id)),
                    key: (*key).into(),
                    value: value.clone(),
                },
            )
        })
        .collect();
    document
        .commit(Transaction::new(transaction_id, actor, commands))
        .expect("edge attribute transaction commits");
    document
}

#[test]
fn builtin_info_and_end_execute_a_workflow() {
    let document = document(
        &[(1, START), (2, WORKFLOW_INFO_KIND), (3, WORKFLOW_END_KIND)],
        &[(10, 1, 2), (11, 2, 3)],
    );
    let host = WorkflowHost::default();
    let id = host
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: json!({"task": "demo"}),
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap()
        .to_string();
    host.run_to_completion(&id).unwrap();

    let state = host.status(&id).unwrap();
    assert_eq!(state.status, ExecutionStatus::Completed);
    assert!(state.completed.contains(&node(2, WORKFLOW_INFO_KIND)));
    assert!(state.completed.contains(&node(3, WORKFLOW_END_KIND)));
}

#[test]
fn condition_executor_branches_via_node_attributes() {
    let document = document(
        &[
            (1, START),
            (2, WORKFLOW_CONDITION_KIND),
            (3, WORKFLOW_END_KIND),
            (4, WORKFLOW_END_KIND),
        ],
        &[(10, 1, 2)],
    );
    let document = with_node_attrs(
        document,
        &[
            (2, WORKFLOW_CONDITION_KEY, AttrValue::Str("flag".into())),
            (
                2,
                WORKFLOW_TRUE_NEXT_KEY,
                AttrValue::Str(node(3, 0).to_string()),
            ),
            (
                2,
                WORKFLOW_FALSE_NEXT_KEY,
                AttrValue::Str(node(4, 0).to_string()),
            ),
        ],
    );
    let host = WorkflowHost::default();

    let true_run = host
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: json!({"flag": true}),
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap()
        .to_string();
    host.run_to_completion(&true_run).unwrap();
    let state = host.status(&true_run).unwrap();
    assert!(state.completed.contains(&node(3, 0)));
    assert!(!state.completed.contains(&node(4, 0)));

    let false_run = host
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: json!({"flag": false}),
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap()
        .to_string();
    host.run_to_completion(&false_run).unwrap();
    let state = host.status(&false_run).unwrap();
    assert!(state.completed.contains(&node(4, 0)));
    assert!(!state.completed.contains(&node(3, 0)));
}

#[test]
fn condition_executor_branches_via_edge_markers() {
    let document = document(
        &[
            (1, START),
            (2, WORKFLOW_CONDITION_KIND),
            (3, WORKFLOW_END_KIND),
        ],
        &[(10, 1, 2), (11, 2, 3)],
    );
    let document = with_node_attrs(
        document,
        &[(2, WORKFLOW_CONDITION_KEY, AttrValue::Str("flag".into()))],
    );
    let document = with_edge_attrs(
        document,
        &[(11, WORKFLOW_BRANCH_KEY, AttrValue::Str("false".into()))],
    );
    let host = WorkflowHost::default();
    let id = host
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: json!({"flag": false}),
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap()
        .to_string();
    host.run_to_completion(&id).unwrap();
    let state = host.status(&id).unwrap();
    assert_eq!(state.status, ExecutionStatus::Completed);
    assert!(state.completed.contains(&node(3, 0)));
}

#[test]
fn host_cancel_all_cancels_only_active_runs() {
    let document = document(&[(1, START)], &[]);
    let host = WorkflowHost::default();
    let id = host
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: Value::Null,
                budget: ExecutionBudget::default(),
            },
        )
        .unwrap()
        .to_string();
    assert_eq!(host.cancel_all(), 1);
    assert_eq!(host.status(&id).unwrap().status, ExecutionStatus::Cancelled);
    assert_eq!(host.cancel_all(), 0);
}

#[test]
fn journal_round_trip_restores_and_resumes_a_waiting_run() {
    let document = document(
        &[(1, START), (2, WORKFLOW_INFO_KIND), (3, WORKFLOW_END_KIND)],
        &[(10, 1, 2), (11, 2, 3)],
    );
    let host = WorkflowHost::default();
    let id = host
        .start(
            &document,
            ExecutionRequest {
                entry: node(1, START),
                initial_state: json!({"seed": 1}),
                budget: ExecutionBudget::new(4, 16),
            },
        )
        .unwrap();
    host.step(&id.to_string()).unwrap();
    let session = host.export_session(&id.to_string()).unwrap();
    let journal = session.to_journal_json().unwrap();
    let restored = pg_workflow::model::WorkflowSession::from_journal_json(&journal).unwrap();
    let host2 = WorkflowHost::default();
    let restored_id = host2.restore_session(restored).unwrap();
    assert_eq!(restored_id, id);
    host2.run_to_completion(&restored_id.to_string()).unwrap();
    let state = host2.status(&restored_id.to_string()).unwrap();
    assert_eq!(state.status, ExecutionStatus::Completed);
    assert_eq!(state.state["seed"], json!(1));
}
