use super::*;
use crate::app_state::tests::test_state;
use pg_agent_core::SessionId;
use pg_model::{Decision, KindId, NodeId, Policy, ReadSet, Transform2D};

const NODE: NodeId = NodeId::from_u128(200);
fn canvas() -> AppState {
    let mut state = test_state();
    state.engine.policies_mut().add(Policy {
        id: "read".into(),
        effect: Decision::Allow,
        resource: Default::default(),
        actor: Default::default(),
        actions: vec![Action::Read],
    });
    state.submit_payload(ResolvedCommand::AddNode {
        id: NODE,
        kind: KindId::from_u128(crate::node_registry::IMAGE),
        parent: None,
        position: 0,
        transform: Transform2D::at(4., 20., 180., 110.),
    });
    for x in 5..=10 {
        state.submit_payload(ResolvedCommand::SetTransform {
            id: NODE,
            transform: Transform2D::at(f64::from(x), 20., 180., 110.),
        });
    }
    assert_eq!(state.engine.version_of(NODE), 7);
    state
}
fn args(s: &AppState) -> Value {
    json!({"document_id":s.engine.document().id,"id":NODE,"x":30,"y":20,"expected_version":7})
}
fn counts(s: &AppState) -> (usize, usize) {
    (s.engine.event_log().len(), s.engine.undo_manager().len())
}
fn verify(s: &mut AppState, before: (usize, usize), actor: ActorId) {
    let moved = Transform2D::at(30., 20., 180., 110.);
    assert_eq!(counts(s), (before.0 + 1, before.1 + 1));
    let event = s.engine.event_log().entries().last().unwrap();
    assert_eq!(event.actor, actor);
    assert_eq!(
        event.payload,
        ResolvedCommand::SetTransform {
            id: NODE,
            transform: moved
        }
    );
    assert_eq!(s.engine.version_of(NODE), 8);
    assert_eq!(s.engine.nodes().get(NODE).unwrap().transform, moved);
    assert!(s.undo());
    assert_eq!(
        s.engine.nodes().get(NODE).unwrap().transform,
        Transform2D::at(10., 20., 180., 110.)
    );
    assert!(s.redo());
    assert_eq!(s.engine.nodes().get(NODE).unwrap().transform, moved);
}

fn drive(
    s: &mut AppState,
    turn: Turn,
    input: String,
    allow: bool,
    mut before: impl FnMut(&mut AppState, &Edit),
) -> (usize, usize, bool) {
    let (tx, rx) = async_channel::bounded(8);
    let doc = s.engine.document().clone();
    let version = doc.change_count();
    let worker = std::thread::spawn(move || {
        let mut session = Session::new(SessionId::generate());
        let result = turn.run(
            input,
            doc,
            Point2D::ORIGIN,
            &tx,
            &mut session,
            &CancellationToken::default(),
        );
        let ok = session
            .events()
            .any(|e| matches!(e, SessionEvent::ToolResult { ok: true, .. }));
        (result, ok)
    });
    let (mut asked, mut applied) = (0, 0);
    while let Ok(event) = rx.recv_blocking() {
        match event {
            Event::Ask(reply) => {
                asked += 1;
                reply.send(allow).unwrap();
            }
            Event::Apply(edit, reply) => {
                assert!(allow);
                applied += 1;
                if edit.guard.is_some() {
                    assert_eq!(
                        edit.transaction.as_ref().unwrap().commands[0].reads,
                        vec![ReadSet::Node {
                            id: NODE,
                            version: 7
                        }]
                    );
                }
                before(s, &edit);
                reply
                    .send(edit.apply(s, version).map(|_| s.engine.document().clone()))
                    .unwrap();
            }
            _ => {}
        }
    }
    let (result, ok) = worker.join().unwrap();
    assert!(matches!(result, Ok(()) | Err(AgentError::Cancelled)));
    (asked, applied, ok)
}

#[test]
fn offline_agent_move_requires_explicit_approval_even_in_yolo() {
    let mut s = canvas();
    let other = canvas();
    let untouched = counts(&other);
    let before = counts(&s);
    let input = format!("{MOVE_NODE} {}", args(&s));
    let tools = s.tools.agent();
    assert!(Arc::ptr_eq(&tools.registry(), &s.tools.agent().registry()));
    assert!(
        tool_specs(&tools, s.engine.document().id, "ask")
            .iter()
            .any(|s| s.name == MOVE_NODE)
    );
    for mode in ["deny", "readonly"] {
        assert_eq!(
            drive(
                &mut s,
                Turn {
                    tools: tools.clone(),
                    permission_mode: mode.into(),
                    ..Turn::default()
                },
                input.clone(),
                true,
                |_, _| {}
            ),
            (0, 0, false)
        );
    }
    for allow in [false, true] {
        let turn = Turn {
            tools: tools.clone(),
            permission_mode: "yolo".into(),
            ..Turn::default()
        };
        assert_eq!(
            drive(&mut s, turn, input.clone(), allow, |_, _| {}),
            (1, usize::from(allow), allow)
        );
    }
    verify(&mut s, before, agent_id());
    assert_eq!(counts(&other), untouched);
}

#[test]
fn cancellation_revocation_conflict_and_wrong_canvas_block_queued_writes() {
    for case in 0..5 {
        let mut s = canvas();
        let input = format!("{MOVE_NODE} {}", args(&s));
        let turn = Turn {
            tools: s.tools.agent(),
            ..Turn::default()
        };
        let mut expected = counts(&s);
        let result = drive(&mut s, turn, input, true, |s, edit| {
            match case {
                0 => edit.run.cancel.cancel(),
                1 => s.tools.set_permission("deny"),
                2 => s.engine.policies_mut().add(Policy {
                    id: "revoke".into(),
                    effect: Decision::Deny,
                    actions: vec![Action::Write],
                    resource: Default::default(),
                    actor: Default::default(),
                }),
                3 => s.submit_payload(ResolvedCommand::SetTransform {
                    id: NODE,
                    transform: Transform2D::at(15., 20., 180., 110.),
                }),
                _ => *s = canvas(),
            }
            expected = counts(s);
        });
        assert_eq!(result, (1, 1, false), "case {case}");
        assert_eq!(counts(&s), expected);
    }
}

#[test]
fn plugin_reload_also_revokes_queued_ordinary_write() {
    let mut s = canvas();
    let before = counts(&s);
    let turn = Turn {
        tools: s.tools.agent(),
        ..Turn::default()
    };
    assert_eq!(
        drive(&mut s, turn, "新建 example".into(), true, |s, _| s
            .tools
            .plugins(vec![])),
        (1, 1, false)
    );
    assert_eq!(counts(&s), before);
}

#[test]
fn wrong_target_old_version_and_no_op_have_no_history() {
    let mut s = canvas();
    let before = counts(&s);
    for (key, value, asks, success) in [
        ("document_id", json!(pg_model::DocumentId::new()), 0, false),
        ("expected_version", json!(6), 1, false),
        ("x", json!(10), 1, true),
        ("actor", json!(agent_id()), 0, false),
    ] {
        let mut arguments = args(&s);
        arguments[key] = value;
        let turn = Turn {
            tools: s.tools.agent(),
            ..Turn::default()
        };
        assert_eq!(
            drive(
                &mut s,
                turn,
                format!("{MOVE_NODE} {arguments}"),
                true,
                |_, _| {}
            ),
            (asks, 0, success)
        );
        assert_eq!(counts(&s), before);
    }
}

#[cfg(feature = "workflow")]
#[test]
fn workflow_plan_moves_once_as_workflow_and_shares_window_registry() {
    use pg_workflow::{
        ExecutionRequest, ExecutionStatus, WORKFLOW_ARGUMENTS_KEY, WORKFLOW_TOOL_KIND,
        WORKFLOW_TOOL_NAME_KEY,
    };
    let mut s = canvas();
    let entry = NodeId::new();
    s.submit_payload(ResolvedCommand::AddNode {
        id: entry,
        kind: KindId::from_u128(WORKFLOW_TOOL_KIND),
        position: 0,
        parent: None,
        transform: Transform2D::at(350., 20., 40., 40.),
    });
    for (key, value) in [
        (WORKFLOW_TOOL_NAME_KEY, MOVE_NODE.into()),
        (WORKFLOW_ARGUMENTS_KEY, args(&s).to_string()),
    ] {
        s.submit_payload(ResolvedCommand::SetAttribute {
            target: pg_model::AttributeTarget::Node(entry),
            key: key.into(),
            value: AttrValue::Str(value),
        });
    }
    let (host, services) = super::super::workflow_executors::create_workflow_host().unwrap();
    let id = host
        .start(
            s.engine.document(),
            ExecutionRequest {
                entry,
                initial_state: json!({}),
                budget: Default::default(),
            },
        )
        .unwrap()
        .to_string();
    let before = counts(&s);
    let tools = s.tools.agent();
    let turn = Turn {
        tools: tools.clone(),
        permission_mode: "trust".into(),
        workflow_host: Some(host.clone()),
        workflow_services: Some(services),
        ..Turn::default()
    };
    let result = drive(
        &mut s,
        turn,
        format!("workflow.run {}", json!({"run_id":id})),
        true,
        |_, edit| {
            assert_eq!(edit.caller.source, CallSource::Workflow);
            assert!(Arc::ptr_eq(&tools.registry(), &edit.run.tools.registry()));
        },
    );
    assert_eq!(result, (1, 1, true));
    assert_eq!(host.status(&id).unwrap().status, ExecutionStatus::Completed);
    assert_ne!(workflow_id(), agent_id());
    verify(&mut s, before, workflow_id());
}

fn bound(s: &AppState, events: Sender<Event>) -> Arc<Run> {
    let run = Arc::new(Run {
        tools: s.tools.agent(),
        events,
        cancel: CancellationToken::default(),
        document: s.engine.document().id,
        snapshot: Mutex::new(s.engine.document().clone()),
        mode: PermissionMode::Trust,
        child: None,
        #[cfg(feature = "workflow")]
        workflow_host: Some(Arc::new(WorkflowHost::default())),
    });
    run.tools.bind(&run).unwrap();
    run
}

#[test]
fn expired_prompt_and_cross_source_identity_are_denied() {
    let s = canvas();
    let (tx, rx) = async_channel::unbounded();
    let run = bound(&s, tx);
    assert!(run.ask_until(std::time::Instant::now()).is_none());
    assert!(rx.is_empty());
    let registry = run.tools.registry();
    for source in [CallSource::Child, CallSource::Workflow] {
        assert!(
            registry
                .discover(Caller {
                    source,
                    actor: agent_id(),
                    document_id: run.document
                })
                .is_empty()
        );
    }
    for source in [CallSource::Drag, CallSource::Shortcut] {
        let specs = registry.discover(Caller {
            source,
            actor: s.actor,
            document_id: run.document,
        });
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, MOVE_NODE);
    }
    s.tools.plugins(vec![]);
    assert!(
        registry
            .discover(Caller {
                source: CallSource::Agent,
                actor: agent_id(),
                document_id: run.document
            })
            .is_empty()
    );
}

struct Retry(Dispatcher);
impl ToolDispatcher for Retry {
    fn specs(&self) -> Vec<ToolSpec> {
        self.0.specs()
    }
    fn risk(&self, name: &str) -> Option<pg_agent_core::ToolRisk> {
        self.0.risk(name)
    }
    fn execute(&self, _: &str, _: &Value) -> AgentResult<String> {
        panic!("missing call identity")
    }
    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        let result = self.0.execute_with(call)?;
        for _ in 0..5 {
            assert_eq!(self.0.execute_with(call)?, result);
        }
        Ok(result)
    }
}
#[test]
fn agent_retries_same_session_call_five_times_without_second_prompt() {
    let mut s = canvas();
    let before = counts(&s);
    let (tx, rx) = async_channel::unbounded();
    let run = bound(&s, tx);
    let model = MockModelAdapter::new();
    model.push_response(ModelResponse::tool_call(MOVE_NODE, args(&s)));
    model.push_response(ModelResponse::text("done"));
    let worker = std::thread::spawn(move || {
        let agent = AgentLoop::new(Box::new(model), Retry(Dispatcher(run.clone())), 3);
        let mut session = Session::new(SessionId::generate());
        agent
            .run_turn_stream_with_cancel(&mut session, "move", &mut |_| Ok(()), &run.cancel)
            .unwrap();
        assert!(
            session
                .events()
                .any(|e| matches!(e, SessionEvent::ToolResult { ok: true, .. }))
        );
    });
    let mut asks = 0;
    while let Ok(event) = rx.recv_blocking() {
        match event {
            Event::Ask(reply) => {
                asks += 1;
                reply.send(true).unwrap();
            }
            Event::Apply(edit, reply) => {
                let version = s.engine.change_count();
                edit.apply(&mut s, version).unwrap();
                reply.send(Ok(s.engine.document().clone())).unwrap();
            }
            _ => {}
        }
    }
    worker.join().unwrap();
    assert_eq!(asks, 1);
    verify(&mut s, before, agent_id());
}
