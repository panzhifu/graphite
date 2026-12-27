use super::*;
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Instant,
};

fn stalled_stream(token: &CancellationToken, stopped: &AtomicBool) -> AgentResult<ModelResponse> {
    let until = Instant::now() + Duration::from_secs(3);
    while !token.is_cancelled() {
        assert!(Instant::now() < until, "token failed to propagate");
        std::thread::park_timeout(Duration::from_millis(5));
    }
    stopped.store(true, Ordering::SeqCst);
    Err(AgentError::Cancelled)
}

#[test]
fn interrupt_cancels_a_descendant_stream_without_stopping_lead() {
    let started = Gate::default();
    let stopped = Arc::new(AtomicBool::default());
    let flag = stopped.clone();
    let model = script(move |path, step, req, token| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("branch")]),
            ("lead", 2) => {
                started.wait(1);
                actions([
                    call("interrupt_agent", json!({"agent":"branch/leaf"})),
                    wait(),
                ])
            }
            ("lead", 3) => {
                assert!(!token.is_cancelled());
                assert!(saw(req, "leaf-stopped"));
                ModelResponse::text("done")
            }
            ("branch", 1) => actions([spawn("leaf"), wait()]),
            ("branch", 2) => {
                assert!(saw(req, "\"kind\":\"cancelled\""));
                ModelResponse::text("leaf-stopped")
            }
            ("branch/leaf", 1) => {
                started.signal();
                return stalled_stream(token, &flag);
            }
            _ => panic!(),
        })
    });
    let session = execute(&engine(model));
    assert!(stopped.load(Ordering::SeqCst));
    assert!(
        session
            .agents()
            .iter()
            .any(|a| a.path == "branch/leaf" && a.status == AgentStatus::Cancelled)
    );
}

#[test]
fn root_cancellation_wakes_only_waiters_and_joins_their_threads() {
    let token = CancellationToken::default();
    let cancel = token.clone();
    let waiting = AtomicUsize::default();
    let observer = move |e| {
        if matches!(
            e,
            CollaborationEvent::Status(AgentInfo {
                status: AgentStatus::Waiting,
                ..
            })
        ) && waiting.fetch_add(1, Ordering::SeqCst) == 1
        {
            cancel.cancel();
        }
    };
    let model = script(|path, _, _, _| {
        let long_wait = call("wait_agent", json!({"timeout_ms":30000}));
        Ok(if path == "lead" {
            actions([spawn("worker"), long_wait])
        } else {
            actions([long_wait])
        })
    });
    let agent = engine(model).with_collaboration(config().with_observer(observer));
    let mut root = Session::new(SessionId::generate());
    let start = Instant::now();
    let result = agent.run_turn_stream_with_cancel(&mut root, "cancel", &mut |_| Ok(()), &token);
    assert!(matches!(result, Err(AgentError::Cancelled)));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(root.agents().len(), 2);
    assert!(
        root.agents()
            .iter()
            .all(|a| a.status == AgentStatus::Cancelled)
    );
    assert!(
        messages(&root)
            .iter()
            .any(|m| m.kind == AgentMessageKind::Cancelled)
    );
    assert_eq!(
        Session::from_jsonl(&root.to_jsonl().unwrap()).unwrap(),
        root
    );
}

#[test]
fn root_adapter_error_cleans_up_a_stream_even_without_explicit_cancel() {
    let started = Gate::default();
    let stopped = Arc::new(AtomicBool::default());
    let flag = stopped.clone();
    let agent = engine(script(move |path, step, _, token| match (path, step) {
        ("lead", 1) => Ok(actions([spawn("slow")])),
        ("lead", 2) => {
            started.wait(1);
            Err(AgentError::Stream("root error".into()))
        }
        ("slow", 1) => {
            started.signal();
            stalled_stream(token, &flag)
        }
        _ => panic!(),
    }));
    let mut root = Session::new(SessionId::generate());
    assert!(matches!(run(&agent, &mut root), Err(AgentError::Stream(_))));
    assert!(stopped.load(Ordering::SeqCst));
    assert!(
        root.agents()
            .iter()
            .any(|a| a.path == "slow" && a.status == AgentStatus::Cancelled)
    );
    assert!(root.to_jsonl().is_ok());
}

#[test]
fn failed_and_panicked_children_notify_parent_without_persisting_adapter_errors() {
    let agent = engine(script(|path, step, req, _| match (path, step) {
        ("lead", 1) => Ok(actions([spawn("bad"), spawn("panic"), wait()])),
        ("lead", _) if saw(req, "\"from\":\"bad\"") && saw(req, "\"from\":\"panic\"") => {
            Ok(ModelResponse::text("failures acknowledged"))
        }
        ("lead", _) => Ok(actions([wait()])),
        ("bad", 1) => Err(AgentError::Http("test-only-private-diagnostic".into())),
        ("panic", 1) => panic!("injected worker panic"),
        _ => panic!(),
    }));
    let session = execute(&agent);
    assert_eq!(
        messages(&session)
            .iter()
            .filter(|m| m.kind == AgentMessageKind::Failed)
            .count(),
        2
    );
    assert!(
        !session
            .to_jsonl()
            .unwrap()
            .contains("test-only-private-diagnostic")
    );
}

#[test]
fn another_agents_input_does_not_wake_lead_and_timeouts_do_not_consume_mail() {
    let waiting = Arc::new(Gate::default());
    let start = waiting.clone();
    let model = script(move |path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([
                spawn("a"),
                spawn("b"),
                call("wait_agent", json!({"timeout_ms":40})),
            ]),
            ("lead", 2) => {
                assert!(result(req, "\"timed_out\":true", true));
                actions([send("a", "finish"), send("b", "finish")])
            }
            ("lead", _) => ModelResponse::text("done"),
            ("a", 1) => {
                start.wait(1);
                actions([send("b", "only-for-b"), wait()])
            }
            ("b", 1) => actions([wait()]),
            ("b", _) if !saw(req, "finish") => actions([wait()]),
            ("a" | "b", _) => {
                assert!(saw(req, "finish"));
                if path == "b" {
                    assert!(saw(req, "only-for-b"));
                }
                ModelResponse::text("ok")
            }
            _ => panic!(),
        })
    });
    let agent=engine(model).with_collaboration(config().with_observer(move |event|{
        if matches!(event,CollaborationEvent::Status(info) if info.path=="lead" && info.status==AgentStatus::Waiting) {waiting.signal();}
    }));
    let root = execute(&agent);
    assert!(root.agents().iter().all(|a| a.status == AgentStatus::Idle));
    assert!(!root.events().any(|e|matches!(e,SessionEvent::Inbox{messages} if messages.iter().any(|m|m.text=="only-for-b"))));
}

struct PendingApproval {
    started: Arc<Gate>,
    root: CancellationToken,
    stopped: Arc<AtomicBool>,
}
impl ApprovalResolver for PendingApproval {
    fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
        panic!("collaboration needs a bound caller")
    }
    fn approve_for(
        &self,
        agent: &str,
        tool: &str,
        args: &Value,
        token: &CancellationToken,
    ) -> AgentResult<bool> {
        if agent == "lead" {
            assert_eq!(token, &self.root);
            return Ok(true);
        }
        assert_eq!(agent, "review");
        assert_ne!(token, &self.root);
        assert_eq!(tool, "send_message");
        assert_eq!(args["agent"], "lead");
        self.started.signal();
        stalled_stream(token, &self.stopped)?;
        unreachable!()
    }
}

#[test]
fn interrupt_aborts_child_approval_with_bound_identity_and_its_own_token() {
    let started = Arc::new(Gate::default());
    let ready = started.clone();
    let token = CancellationToken::default();
    let stopped = Arc::new(AtomicBool::default());
    let agent = engine(script(move |path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("review")]),
            ("lead", 2) => {
                ready.wait(1);
                actions([call("interrupt_agent", json!({"agent":"review"})), wait()])
            }
            ("lead", 3) => {
                assert!(saw(req, "\"kind\":\"cancelled\""));
                ModelResponse::text("done")
            }
            ("review", 1) => actions([send("lead", "not authorized")]),
            _ => panic!(),
        })
    }))
    .with_permission(PermissionMode::Default)
    .with_approval(Box::new(PendingApproval {
        started,
        root: token.clone(),
        stopped: stopped.clone(),
    }));
    let mut root = Session::new(SessionId::generate());
    let reason = agent
        .run_turn_stream_with_cancel(&mut root, "test", &mut |_| Ok(()), &token)
        .unwrap();
    assert_eq!(reason, TurnEndReason::Completed);
    assert!(stopped.load(Ordering::SeqCst));
    assert!(!token.is_cancelled());
    assert!(!messages(&root).iter().any(|m| m.text == "not authorized"));
    assert_eq!(
        Session::from_jsonl(&root.to_jsonl().unwrap()).unwrap(),
        root
    );
}

#[test]
fn exhausted_parent_cancels_active_descendant_and_lead_can_finish() {
    let started = Gate::default();
    let stopped = Arc::new(AtomicBool::default());
    let flag = stopped.clone();
    let model = script(move |path, step, req, token| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("parent"), wait()]),
            ("lead", _) => {
                assert!(saw(req, "\"kind\":\"max_steps\""));
                ModelResponse::text("done")
            }
            ("parent", 1) => actions([spawn("child")]),
            ("parent", _) => {
                started.wait(1);
                actions([call("list_agents", json!({}))])
            }
            ("parent/child", 1) => {
                started.signal();
                return stalled_stream(token, &flag);
            }
            _ => panic!(),
        })
    });
    let agent = AgentLoop::from_shared(model, Host::new("lead"))
        .with_step_limit(Some(4))
        .with_collaboration(config());
    let session = execute(&agent);
    assert!(stopped.load(Ordering::SeqCst));
    assert!(
        messages(&session)
            .iter()
            .any(|m| m.to == "parent" && m.kind == AgentMessageKind::Cancelled)
    );
    assert!(
        session
            .agents()
            .iter()
            .any(|a| a.path == "parent" && a.status == AgentStatus::MaxSteps)
    );
}

#[test]
fn exhausted_lead_keeps_mail_not_yet_projected_to_model() {
    let model = script(|path, _, _, _| {
        Ok(if path == "lead" {
            actions([spawn("child"), wait()])
        } else {
            ModelResponse::text("last delivery")
        })
    });
    let agent = AgentLoop::from_shared(model, Host::new("lead"))
        .with_step_limit(Some(1))
        .with_collaboration(config());
    let mut root = Session::new(SessionId::generate());
    assert_eq!(run(&agent, &mut root).unwrap(), TurnEndReason::MaxSteps);
    let saved = Session::from_jsonl(&root.to_jsonl().unwrap()).unwrap();
    assert!(
        matches!(saved.events().last(),Some(SessionEvent::TurnEnd {reason}) if reason=="max_steps")
    );
    assert!(saved.events().any(|e|matches!(e,SessionEvent::Inbox{messages} if messages.iter().any(|m|m.text=="last delivery"))));
}

#[test]
fn final_text_step_does_not_block_on_a_descendant_when_no_budget_remains() {
    let started = Gate::default();
    let stopped = Arc::new(AtomicBool::default());
    let flag = stopped.clone();
    let model = script(move |path, step, _, token| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("slow")]),
            ("lead", 2) => {
                started.wait(1);
                ModelResponse::text("provisional")
            }
            ("slow", 1) => {
                started.signal();
                return stalled_stream(token, &flag);
            }
            _ => panic!(),
        })
    });
    let agent = AgentLoop::from_shared(model, Host::new("lead"))
        .with_step_limit(Some(2))
        .with_collaboration(config());
    let mut root = Session::new(SessionId::generate());
    assert_eq!(run(&agent, &mut root).unwrap(), TurnEndReason::MaxSteps);
    assert!(stopped.load(Ordering::SeqCst));
    assert!(
        messages(&root)
            .iter()
            .any(|m| m.kind == AgentMessageKind::Cancelled)
    );
}

#[test]
fn non_collaborating_loop_calls_the_original_resolver() {
    struct Legacy(Arc<AtomicBool>);
    impl ApprovalResolver for Legacy {
        fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
            self.0.store(true, Ordering::SeqCst);
            Ok(false)
        }
        fn approve_for(
            &self,
            _: &str,
            _: &str,
            _: &Value,
            _: &CancellationToken,
        ) -> AgentResult<bool> {
            panic!("legacy loop should not supply collaboration identity")
        }
    }
    let model = MockModelAdapter::new();
    let called = Arc::new(AtomicBool::default());
    model.push_response(ModelResponse::tool_call("list_agents", json!({})));
    model.push_response(ModelResponse::text("done"));
    let agent = AgentLoop::new(Box::new(model), Host::new("lead"))
        .with_step_limit(Some(2))
        .with_permission(PermissionMode::Default)
        .with_approval(Box::new(Legacy(called.clone())));
    let mut root = Session::new(SessionId::generate());
    assert_eq!(run(&agent, &mut root).unwrap(), TurnEndReason::Completed);
    assert!(root.events().any(
        |e| matches!(e,SessionEvent::ToolResult{ok:false,output,..} if output=="permission denied")
    ));
    assert!(called.load(Ordering::SeqCst));
}
