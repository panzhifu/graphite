use pg_agent_canvas_host::{
    CallSource, CanvasContext, CanvasPort, CanvasToolkit, HostTools, MoveFailure, MoveGuard,
    OperationError, OperationStatus, PortError, Receipt, canvas_tool_registry,
};
use pg_agent_core::{
    AgentLoop, AgentResult, CancellationToken, MockModelAdapter, ModelResponse, Session,
    SessionEvent, SessionId, ToolDispatcher, ToolInvocation, ToolRisk, ToolSpec,
};
use pg_model::{
    Action, ActorId, Attributes, CommandEngine, Decision, Document, DocumentId, KindId, MOVE_NODE,
    MoveNodeRequest, NodeId, OperationId, Point2D, Policy, Principal, PrincipalKind, ReadSet,
    ResolvedCommand, Revision, Transaction, Transform2D,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const ACTOR: ActorId = ActorId::from_u128(10);
const NODE: NodeId = NodeId::from_u128(20);
fn grant(engine: &mut CommandEngine, effect: Decision, actions: Vec<Action>) {
    engine.policies_mut().add(Policy {
        id: "grant".into(),
        effect,
        actions,
        resource: Attributes::new(),
        actor: Attributes::new(),
    });
}
fn engine() -> CommandEngine {
    let mut engine = CommandEngine::new(Document::new(DocumentId::new()));
    engine.register_principal(Principal::new(ACTOR, PrincipalKind::Agent));
    engine.set_local_actor(ACTOR);
    grant(
        &mut engine,
        Decision::Allow,
        vec![Action::Create, Action::Write, Action::Read],
    );
    let mut ctx = CanvasContext::new(engine, ACTOR, CallSource::Workflow);
    ctx.submit_payload(
        ResolvedCommand::AddNode {
            id: NODE,
            kind: KindId::from_u128(3),
            parent: None,
            position: 0,
            transform: Transform2D::at(10., 20., 180., 110.),
        },
        vec![],
    )
    .unwrap();
    for i in 1..=6 {
        ctx.submit_payload(
            ResolvedCommand::SetTransform {
                id: NODE,
                transform: Transform2D::at(4. + f64::from(i), 20., 180., 110.),
            },
            vec![ctx.node_read(NODE)],
        )
        .unwrap();
    }
    let engine = ctx.into_port::<CommandEngine>().unwrap();
    assert_eq!(engine.version_of(NODE), 7);
    engine
}
fn request(e: &CommandEngine) -> MoveNodeRequest {
    MoveNodeRequest {
        operation_id: OperationId::new(),
        document_id: e.id,
        node_id: NODE,
        expected_version: 7,
        target: Point2D::from_f64(30., 20.),
    }
}
fn args(r: &MoveNodeRequest) -> Value {
    json!({"document_id":r.document_id,"id":r.node_id,"expected_version":r.expected_version,"x":30,"y":20})
}
fn tools() -> CanvasToolkit {
    canvas_tool_registry(KindId::from_u128(3), vec![])
        .with_authorizer(|who, spec, _| who.actor == ACTOR && spec.name == MOVE_NODE)
        .with_move_approval(|_| Some(Instant::now() + Duration::from_secs(30)))
}
fn run(
    tools: &CanvasToolkit,
    port: &mut dyn CanvasPort,
    source: CallSource,
    request: &MoveNodeRequest,
) -> Result<OperationStatus, OperationError> {
    tools.move_node(
        port,
        ACTOR,
        source,
        request.clone(),
        &CancellationToken::default(),
    )
}
fn assert_move(engine: &mut CommandEngine) {
    let original = Transform2D::at(10., 20., 180., 110.);
    let moved = Transform2D::at(30., 20., 180., 110.);
    assert_eq!(engine.nodes().get(NODE).unwrap().transform, moved);
    assert_eq!(engine.version_of(NODE), 8);
    assert_eq!(engine.event_log().len(), 8);
    let event = engine.event_log().entries().last().unwrap();
    assert_eq!(event.actor, ACTOR);
    assert_eq!(
        event.payload,
        ResolvedCommand::SetTransform {
            id: NODE,
            transform: moved
        }
    );
    assert_eq!(engine.undo_manager().len(), 8);
    engine.undo().unwrap();
    assert_eq!(engine.nodes().get(NODE).unwrap().transform, original);
    assert!(engine.undo_manager().can_redo());
    engine.redo().unwrap();
    assert_eq!(engine.nodes().get(NODE).unwrap().transform, moved);
}
#[test]
fn four_sources_share_one_journal_and_only_one_undo_unit() {
    let tools = tools();
    let mut other = engine();
    for source in [
        CallSource::Drag,
        CallSource::Shortcut,
        CallSource::Workflow,
        CallSource::Agent,
    ] {
        let mut e = engine();
        let r = request(&e);
        let expected = OperationStatus::Committed(Some(Receipt {
            version: 8,
            change_id: 8,
        }));
        assert_eq!(run(&tools, &mut e, source, &r), Ok(expected));
        for via in [
            CallSource::Drag,
            CallSource::Shortcut,
            CallSource::Agent,
            CallSource::Workflow,
        ] {
            for _ in 0..4 {
                assert_eq!(run(&tools, &mut e, via, &r), Ok(expected));
            }
        }
        let mut altered = r.clone();
        altered.target = Point2D::from_f64(31., 20.);
        assert_eq!(
            run(&tools, &mut e, source, &altered),
            Err(OperationError::IdConflict)
        );
        assert_eq!(
            run(&tools, &mut other, source, &r),
            Err(OperationError::Denied)
        );
        altered.document_id = other.id;
        assert_eq!(
            run(&tools, &mut other, source, &altered),
            Err(OperationError::IdConflict)
        );
        assert_move(&mut e);
        let edits = e.change_count();
        assert_eq!(run(&tools, &mut e, source, &r), Ok(expected));
        assert_eq!(edits, e.change_count());
        grant(&mut e, Decision::Deny, vec![Action::Write]);
        assert_eq!(run(&tools, &mut e, source, &r), Err(OperationError::Denied));
    }
    assert_eq!(other.undo_manager().len(), 7);
    assert_eq!(other.change_count(), 7);
    assert_eq!(other.version_of(NODE), 7);
}
#[test]
fn no_op_is_remembered_even_when_the_version_changes() {
    let tools = tools();
    let mut e = engine();
    let mut r = request(&e);
    r.target = Point2D::from_f64(10., 20.);
    let before = e.lamport();
    assert_eq!(
        run(&tools, &mut e, CallSource::Drag, &r),
        Ok(OperationStatus::Committed(None))
    );
    assert_eq!(e.lamport(), before);
    assert_eq!(e.undo_manager().len(), 7);
    let next = request(&e);
    run(&tools, &mut e, CallSource::Shortcut, &next).unwrap();
    assert_eq!(
        run(&tools, &mut e, CallSource::Drag, &r),
        Ok(OperationStatus::Committed(None))
    );
    assert_move(&mut e);
}
#[test]
fn approval_expired_cancelled_revoked_or_missing_never_writes() {
    let mut e = engine();
    let r = request(&e);
    let expired = tools().with_move_approval(|_| Some(Instant::now()));
    let absent = tools().with_move_approval(|_| None);
    let cancelled = tools().with_move_approval(|approval| {
        approval.cancellation.cancel();
        Some(Instant::now() + Duration::from_secs(1))
    });
    let allowed = Arc::new(AtomicBool::new(true));
    let switch = allowed.clone();
    let revoked = tools()
        .with_authorizer(move |_, _, _| switch.load(Ordering::Acquire))
        .with_move_approval(move |_| {
            allowed.store(false, Ordering::Release);
            Some(Instant::now() + Duration::from_secs(1))
        });
    for (registry, reason) in [
        (expired, OperationError::ConfirmationRequired),
        (absent, OperationError::ConfirmationRequired),
        (cancelled, OperationError::Cancelled),
        (revoked, OperationError::Denied),
    ] {
        assert_eq!(
            run(&registry, &mut e, CallSource::Workflow, &r),
            Err(reason)
        );
    }
    let mut stale = r.clone();
    stale.expected_version -= 1;
    assert_eq!(
        run(&tools(), &mut e, CallSource::Agent, &stale),
        Err(OperationError::VersionConflict)
    );
    assert_eq!(
        run(&tools(), &mut e, CallSource::Child, &r),
        Err(OperationError::Denied)
    );
    grant(&mut e, Decision::Deny, vec![Action::Read]);
    assert_eq!(
        run(&tools(), &mut e, CallSource::Shortcut, &r),
        Err(OperationError::Denied)
    );
    assert_eq!(e.change_count(), 7);
    assert_eq!(e.undo_manager().len(), 7);
}

enum Fault {
    Approved(ActorId),
    LostReply,
    Changed,
    Revoked,
    Switched,
    Cancel(CancellationToken),
}
struct Transfer {
    engine: CommandEngine,
    fault: Fault,
    attempts: usize,
}
impl CanvasPort for Transfer {
    fn document(&self) -> &Document {
        self.engine.document()
    }
    fn next_revision(&mut self, actor: ActorId) -> Revision {
        self.engine.revision_for(actor)
    }
    fn submit(&mut self, _: Transaction) -> Result<(), PortError> {
        panic!("unguarded submission")
    }
    fn undo_last(&mut self) -> Result<(), PortError> {
        panic!()
    }
    fn submit_move(&mut self, tx: Transaction, guard: MoveGuard) -> Result<Receipt, MoveFailure> {
        self.attempts += 1;
        assert_eq!(tx.commands.len(), 1);
        assert_eq!(
            tx.commands[0].reads,
            vec![ReadSet::Node {
                id: NODE,
                version: 7
            }]
        );
        match &self.fault {
            Fault::Approved(local) => {
                guard.check(self.document())?;
                assert_eq!(guard.caller().actor, tx.actor);
                self.engine
                    .submit_approved_agent_silent(*local, tx)
                    .map_err(PortError::Rejected)?;
                return Ok(Receipt {
                    version: self.engine.version_of(NODE),
                    change_id: self.engine.change_count(),
                });
            }
            Fault::LostReply => {}
            Fault::Changed => {
                let tx = pg_model::TransactionId::new();
                let revision = self.engine.revision_for(ACTOR);
                let command = pg_model::Command::new(
                    pg_model::EventId::new(),
                    tx,
                    ACTOR,
                    revision,
                    vec![],
                    ResolvedCommand::SetTransform {
                        id: NODE,
                        transform: Transform2D::at(99., 20., 180., 110.),
                    },
                );
                self.engine
                    .submit(pg_model::Transaction::new(tx, ACTOR, vec![command]))
                    .map_err(PortError::Rejected)?;
            }
            Fault::Revoked => grant(&mut self.engine, Decision::Deny, vec![Action::Write]),
            Fault::Switched => self.engine = engine(),
            Fault::Cancel(token) => token.cancel(),
        }
        guard.check(self.document())?;
        self.engine.submit(tx).map_err(PortError::Rejected)?;
        Err(PortError::Closed.into())
    }
}
#[test]
fn queued_host_rechecks_at_destination_and_lost_reply_is_not_a_retry() {
    let cancel = CancellationToken::default();
    for (fault, expected, edits) in [
        (Fault::Changed, Err(OperationError::VersionConflict), 8),
        (Fault::Revoked, Err(OperationError::Denied), 7),
        (Fault::Switched, Err(OperationError::Denied), 7),
        (
            Fault::LostReply,
            Ok(OperationStatus::Unknown { attempt: 1 }),
            8,
        ),
        (
            Fault::Cancel(cancel.clone()),
            Err(OperationError::Cancelled),
            7,
        ),
    ] {
        let tools = tools();
        let mut port = Transfer {
            engine: engine(),
            fault,
            attempts: 0,
        };
        let r = request(&port.engine);
        assert_eq!(
            tools.move_node(&mut port, ACTOR, CallSource::Agent, r.clone(), &cancel),
            expected
        );
        if matches!(port.fault, Fault::LostReply) {
            for _ in 0..5 {
                assert_eq!(run(&tools, &mut port, CallSource::Agent, &r), expected);
            }
        } else {
            assert_ne!(
                port.engine.nodes().get(NODE).unwrap().transform.position,
                r.target
            );
        }
        assert_eq!(port.attempts, 1);
        assert_eq!(port.engine.event_log().len(), edits);
        assert_eq!(port.engine.undo_manager().len(), edits);
    }
}

struct RetryingHost {
    host: HostTools,
    retries: Arc<AtomicUsize>,
}
impl ToolDispatcher for RetryingHost {
    fn specs(&self) -> Vec<ToolSpec> {
        self.host.specs()
    }
    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.host.risk(name)
    }
    fn execute(&self, _: &str, _: &Value) -> AgentResult<String> {
        panic!("missing invocation identity")
    }
    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        let first = self.host.execute_with(call)?;
        for _ in 0..5 {
            assert_eq!(self.host.execute_with(call)?, first);
            self.retries.fetch_add(1, Ordering::Relaxed);
        }
        Ok(first)
    }
}
#[test]
fn agent_loop_reuses_the_session_and_call_and_requires_prior_target_version() {
    let e = engine();
    let r = request(&e);
    let arguments = args(&r);
    let approvals = Arc::new(Mutex::new(Vec::new()));
    let seen = approvals.clone();
    let registry = tools().with_move_approval(move |a| {
        seen.lock().unwrap().push(a.id.to_owned());
        Some(Instant::now() + Duration::from_secs(20))
    });
    let host = HostTools::new(registry, e, ACTOR);
    assert!(host.allows(MOVE_NODE, &arguments));
    assert!(!host.allows(MOVE_NODE, &json!({"id":NODE,"x":30,"y":20})));
    let mut forged = arguments.clone();
    forged["actor"] = json!(ACTOR);
    assert!(!host.allows(MOVE_NODE, &forged));
    assert!(host.execute(MOVE_NODE, &arguments).is_err());
    let retries = Arc::new(AtomicUsize::new(0));
    let adapter = MockModelAdapter::new();
    adapter.push_response(ModelResponse::tool_call(MOVE_NODE, arguments));
    adapter.push_response(ModelResponse::text("done"));
    let agent = AgentLoop::new(
        Box::new(adapter),
        RetryingHost {
            host,
            retries: retries.clone(),
        },
    )
    .with_step_limit(Some(3));
    let mut session = Session::new(SessionId::new("sample"));
    agent.run_turn(&mut session, "move").unwrap();
    let id = session
        .events()
        .find_map(|event| match event {
            SessionEvent::ToolResult {
                ok: true,
                output,
                call_id,
                ..
            } => {
                let value: Value = serde_json::from_str(output).unwrap();
                assert_eq!(value["version"], 8);
                assert_eq!(value["change_id"], 8);
                Some(call_id.as_str())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        *approvals.lock().unwrap(),
        vec![format!("agent:6:sample:{id}")]
    );
    assert_eq!(retries.load(Ordering::Relaxed), 5);
}

#[test]
fn pending_approval_allows_a_concurrent_replay_but_no_second_submission() {
    let mut primary = engine();
    let mut other = CommandEngine::new(primary.document().clone());
    let r = request(&primary);
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let tools = tools().with_move_approval(move |_| {
        entered.send(()).unwrap();
        wait.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        Some(Instant::now() + Duration::from_secs(30))
    });
    std::thread::scope(|scope| {
        let pending = scope.spawn(|| run(&tools, &mut primary, CallSource::Workflow, &r));
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let duplicate = run(&tools, &mut other, CallSource::Shortcut, &r);
        release.send(()).unwrap();
        assert_eq!(duplicate, Ok(OperationStatus::InProgress));
        assert!(matches!(
            pending.join().unwrap(),
            Ok(OperationStatus::Committed(Some(_)))
        ));
    });
    assert_eq!(other.change_count(), 7);
    assert_move(&mut primary);
}

#[test]
fn known_rejection_can_retry_only_the_original_request_and_operation_limit_fails_closed() {
    let allow = Arc::new(AtomicBool::new(false));
    let live = allow.clone();
    let tools = tools()
        .with_operation_limit(1)
        .with_move_approval(move |_| {
            live.load(Ordering::Acquire)
                .then(|| Instant::now() + Duration::from_secs(5))
        });
    let mut e = engine();
    let r = request(&e);
    let workflow = pg_agent_canvas_host::move_request(r.operation_id, &args(&r)).unwrap();
    assert_eq!(workflow, r);
    assert_eq!(
        run(&tools, &mut e, CallSource::Workflow, &workflow),
        Err(OperationError::ConfirmationRequired)
    );
    allow.store(true, Ordering::Release);
    let mut altered = r.clone();
    altered.expected_version = 6;
    assert_eq!(
        run(&tools, &mut e, CallSource::Workflow, &altered),
        Err(OperationError::IdConflict)
    );
    assert!(matches!(
        run(&tools, &mut e, CallSource::Workflow, &workflow),
        Ok(OperationStatus::Committed(Some(_)))
    ));
    let mut next = r.clone();
    next.operation_id = OperationId::new();
    next.expected_version = 8;
    assert_eq!(
        run(&tools, &mut e, CallSource::Drag, &next),
        Err(OperationError::Capacity)
    );
    assert_eq!(
        run(&tools, &mut e, CallSource::Child, &r),
        Err(OperationError::Denied)
    );
    assert_move(&mut e);
}

#[test]
fn approved_agent_remains_author_while_the_local_editor_owns_history() {
    let mut e = engine();
    let local = ActorId::new();
    e.register_principal(Principal::new(local, PrincipalKind::User));
    e.set_local_actor(local);
    let r = request(&e);
    let before = e.undo_manager().len();
    let mut port = Transfer {
        engine: e,
        fault: Fault::Approved(local),
        attempts: 0,
    };
    let tools = tools();
    for _ in 0..3 {
        assert_eq!(
            run(&tools, &mut port, CallSource::Agent, &r),
            Ok(OperationStatus::Committed(Some(Receipt {
                version: 8,
                change_id: 8
            })))
        );
    }
    assert_eq!(port.attempts, 1);
    assert_eq!(
        port.engine.event_log().entries().last().unwrap().actor,
        ACTOR
    );
    assert_eq!(port.engine.undo_manager().peer(), local);
    assert_eq!(port.engine.undo_manager().len(), before + 1);
    port.engine.undo().unwrap();
    assert_eq!(
        port.engine.nodes().get(NODE).unwrap().transform.position,
        Point2D::from_f64(10., 20.)
    );
    port.engine.redo().unwrap();
    assert_eq!(
        port.engine.nodes().get(NODE).unwrap().transform.position,
        r.target
    );
}
