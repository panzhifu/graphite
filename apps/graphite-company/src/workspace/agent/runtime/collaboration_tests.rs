use super::*;
use crate::{
    app_state::tests::test_state,
    workspace::agent::{
        approval::{Activity, Request},
        collaboration::{Streams, history},
    },
};
use pg_agent_core::{AgentStatus, Message, ModelAction, ModelRequest, ModelStreamEvent, SessionId};
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

struct Script<F>(F);

impl<F> ModelAdapter for Script<F>
where
    F: Fn(&str, &ModelRequest, &CancellationToken) -> ModelResponse + Send + Sync,
{
    fn name(&self) -> &str {
        "script"
    }

    fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
        panic!("host must use cancellable streaming");
    }

    fn complete_stream_with_cancel(
        &self,
        request: &ModelRequest,
        emit: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
        token: &CancellationToken,
    ) -> AgentResult<ModelResponse> {
        let Message::System { text } = &request.messages[0] else {
            panic!("missing prompt")
        };
        let path = text
            .split_once("Agent path: ")
            .and_then(|(_, rest)| rest.split_once('.'))
            .map_or("single", |(path, _)| path);
        emit(ModelStreamEvent::TextDelta(format!("输出-{path}")))?;
        let r = (self.0)(path, request, token);

        Ok(r)
    }
}

fn online() -> Turn {
    Turn {
        mode: Mode::Collaborate,
        config: Some(ModelProviderConfig {
            provider: "ollama".into(),
            api: "openai-completions".into(),
            api_key: None,
            base_url: String::new(),
            model: "script".into(),
            reasoning_effort: None,
        }),
        plugin_tools: vec![tests::fake_plugin_tool()],
        #[cfg(feature = "workflow")]
        workflow_host: Some(Arc::new(WorkflowHost::default())),
        ..Turn::default()
    }
}

fn simulate(
    turn: Turn,
    state: &mut AppState,
    session: &mut Session,
    script: impl Fn(&str, &ModelRequest, &CancellationToken) -> ModelResponse + Send + Sync + 'static,
    mut approve: impl FnMut(&Request) -> Option<bool>,
) -> Vec<String> {
    let (events, rx) = async_channel::bounded(8);
    let mut activity = Activity::default();
    let port = Port::new(state.engine.document().clone(), events, activity.begin());
    let mut streams = Streams::default();
    let mut lines = vec![];
    std::thread::scope(|scope| {
        let job = scope.spawn(move || {
            turn.run_with("执行".into(), Point2D::ORIGIN, port, session, |config| {
                assert_eq!(config.provider, "ollama");
                Ok(Arc::new(Script(script)))
            })
        });
        while let Ok(event) = rx.recv_blocking() {
            activity.prune();
            match event {
                Event::Collaboration { event, skipped } => streams.push(&mut lines, event, skipped),
                Event::Ask(request) => {
                    let id = request.id;
                    activity.enqueue(request);
                    let current = activity.front().unwrap();
                    assert_eq!(current.id, id);
                    if let Some(decision) = approve(current) {
                        assert_eq!(activity.resolve(id, decision), Some(decision));
                    }
                }
                Event::Apply(edit, reply) => {
                    let version = state.engine.change_count();
                    edit.apply(state, version).unwrap();
                    reply.send(Ok(state.engine.document().clone())).unwrap();
                }
                Event::Stream(_) | Event::PruneApprovals => {}
                Event::Finished(..) => panic!("only the panel thread wrapper sends completion"),
            }
        }
        job.join().unwrap().unwrap();
    });
    activity.prune();
    assert!(activity.front().is_none());
    lines
}

fn call(name: &str, arguments: Value) -> ModelAction {
    ModelAction::ToolCall {
        name: name.into(),
        arguments,
    }
}

fn spawn(name: &str) -> ModelAction {
    call(
        "spawn_agent",
        json!({"name":name, "description":format!("角色-{name}"), "prompt":"分析"}),
    )
}

fn wait() -> ModelAction {
    call("wait_agent", json!({"timeout_ms":3000}))
}

fn actions(actions: Vec<ModelAction>) -> ModelResponse {
    ModelResponse {
        actions,
        usage: None,
        stop_reason: pg_agent_core::StopReason::Stop,
    }
}

fn received(request: &ModelRequest, needle: &str) -> bool {
    request
        .messages
        .iter()
        .any(|m| matches!(m, Message::User { text } if text.contains(needle)))
}

fn result(request: &ModelRequest, name: &str) -> Option<bool> {
    request.messages.iter().rev().find_map(|m| match m {
        Message::ToolResult { name: tool, ok, .. } if tool == name => Some(*ok),
        _ => None,
    })
}

#[test]
fn parallel_members_exchange_read_only_results_then_restore_and_wake_one_member() {
    let mut state = test_state();
    let mut session = Session::new(SessionId::generate());
    let before = state.engine.document().clone();
    let mut queries = vec![];
    let gate = (Mutex::new(0), Condvar::new());
    simulate(
        online(),
        &mut state,
        &mut session,
        move |path, request, _| {
            let has = |name: &str| request.tools.iter().any(|t| t.name == name);
            if path == "lead" {
                assert!(has("canvas.create_node") && has("plugin.test-plugin.echo"));
                #[cfg(feature = "workflow")]
                assert!(has("workflow.start"));
                if result(request, "spawn_agent").is_none() {
                    return actions(vec![spawn("left"), spawn("right"), wait()]);
                }
                if received(request, "left-done") && received(request, "right-done") {
                    return ModelResponse::text("已汇总两名成员");
                }
                return actions(vec![wait()]);
            }
            assert!(has("canvas.query_graph") && has("list_agents") && has("send_message"));
            assert!(
                !has("canvas.create_node")
                    && !has("plugin.test-plugin.echo")
                    && !has("workflow.start")
            );
            let peer = if path == "left" { "right" } else { "left" };
            if let Some(ok) = result(request, "canvas.query_graph") {
                assert_eq!(ok, path == "left");
                assert_eq!(result(request, "canvas.create_node"), Some(false));
                assert!(received(request, &format!("from-{peer}")));
                return ModelResponse::text(format!("{path}-done"));
            }
            // No member can send until both independent model calls are in flight.
            let mut count = gate.0.lock().unwrap();
            *count += 1;
            gate.1.notify_all();
            let (count, _) = gate
                .1
                .wait_timeout_while(count, Duration::from_secs(3), |n| *n < 2)
                .unwrap();
            assert_eq!(*count, 2);
            actions(vec![
                call("canvas.query_graph", json!({})),
                call(
                    "canvas.create_node",
                    json!({"text":"forbidden","x":1,"y":2}),
                ),
                call(
                    "send_message",
                    json!({"agent":peer,"message":format!("from-{path}")}),
                ),
                wait(),
            ])
        },
        |request| {
            assert_ne!(request.tool, "canvas.create_node");
            if request.tool == "canvas.query_graph" {
                let Origin::Member(path) = &request.origin else {
                    panic!("missing member")
                };
                queries.push(path.clone());
                return Some(path == "left");
            }
            if request.tool == "spawn_agent" {
                assert_eq!(request.origin, Origin::Main);
            }
            Some(true)
        },
    );
    queries.sort();
    assert_eq!(queries, ["left", "right"]);
    assert_eq!(&before, state.engine.document());
    assert_eq!(session.agents().len(), 3);
    let member_id = session
        .agents()
        .iter()
        .find(|info| info.path == "left")
        .unwrap()
        .session_id
        .clone();
    let saved = session.to_jsonl().unwrap();
    assert!(saved.contains("\"provider\":\"ollama\""));
    let mut restored = Session::from_jsonl(&saved).unwrap();
    let transcript = history(&restored).join("\n");
    assert_eq!(restored, session);
    assert!(transcript.contains("成员目录") && transcript.contains("角色-left"));
    assert!(transcript.contains("left → right") && transcript.contains("right → left"));
    assert!(transcript.contains("已汇总两名成员"));
    assert_eq!(transcript.matches("完成 · left → 主 Agent").count(), 1);
    assert_eq!(restored.to_jsonl().unwrap(), saved);

    simulate(
        online(),
        &mut state,
        &mut restored,
        |path, request, _| match path {
            "lead" if received(request, "已续接") => ModelResponse::text("续接完成"),
            "lead" => actions(vec![
                call("send_message", json!({"agent":"left","message":"继续分析"})),
                wait(),
            ]),
            "left" => {
                assert!(received(request, "继续分析"));
                assert!(
                    request
                        .messages
                        .iter()
                        .any(|m| matches!(m, Message::Assistant { text } if text == "left-done"))
                );
                ModelResponse::text("已续接")
            }
            _ => panic!("unaddressed member woke up"),
        },
        |_| Some(true),
    );
    assert!(
        restored
            .agents()
            .iter()
            .any(|info| info.path == "left" && info.session_id == member_id)
    );
    assert!(history(&restored).join("\n").contains("续接完成"));

    // A plain follow-up must not silently enable or wake a restored tree.
    let previous = restored.agents().to_vec();
    let mut single = online();
    single.mode = Mode::Single;
    let lines = simulate(
        single,
        &mut state,
        &mut restored,
        |path, req, _| {
            assert_eq!(path, "single");
            assert!(!req.tools.iter().any(|tool| tool.name == "spawn_agent"));
            ModelResponse::text("普通对话")
        },
        |_| panic!("unexpected call"),
    );
    assert!(lines.is_empty());
    assert_eq!(previous, restored.agents());
    assert!(restored.to_jsonl().is_ok());
}

#[test]
fn plain_follow_up_rejects_moved_collaboration_before_connecting_or_writing() {
    let mut state = test_state();
    let mut original = Session::new(SessionId::generate());
    simulate(
        online(),
        &mut state,
        &mut original,
        |path, _, _| {
            assert_eq!(path, "lead");
            ModelResponse::text("只属于原范围的记录")
        },
        |_| panic!("unexpected approval"),
    );
    let saved = original.to_jsonl().unwrap();
    let document = state.engine.document().clone();
    let other = Document::new(pg_model::DocumentId::new());
    for (snapshot, provider) in [
        (other, Some("ollama")),
        (document.clone(), Some("openai-compatible")),
        (document.clone(), None),
    ] {
        let mut restored = Session::from_jsonl(&saved).unwrap();
        let turn = Turn {
            config: provider.map(|name| ModelProviderConfig {
                provider: name.into(),
                api: "openai-completions".into(),
                api_key: None,
                base_url: String::new(),
                model: "script".into(),
                reasoning_effort: None,
            }),
            ..Turn::default()
        };
        let (events, rx) = async_channel::bounded(8);
        let port = Port::new(snapshot, events, CancellationToken::default());
        let result = turn.run_with(
            "普通续问".into(),
            Point2D::ORIGIN,
            port,
            &mut restored,
            |_| panic!("out-of-scope history reached the adapter"),
        );
        assert!(matches!(result, Err(AgentError::InvalidEvent(_))));
        assert!(rx.is_empty(), "no UI, approval or edit event may escape");
        assert_eq!(restored, original);
        assert_eq!(restored.to_jsonl().unwrap(), saved);
        assert_eq!(state.engine.document(), &document);
    }
}

#[test]
fn cancelling_nested_member_during_approval_keeps_parent_and_lead_alive() {
    let mut session = Session::new(SessionId::generate());
    let mut state = test_state();
    let (tokens, rx) = mpsc::channel();
    let mut interrupted = false;
    simulate(
        online(),
        &mut state,
        &mut session,
        move |path, request, cancel| match path {
            "lead" if received(request, "上级已处理") => ModelResponse::text("主任务完成"),
            "lead" if result(request, "spawn_agent").is_none() => {
                actions(vec![spawn("team"), wait()])
            }
            "team" if result(request, "spawn_agent").is_none() => {
                actions(vec![spawn("check"), wait()])
            }
            "team" if received(request, "cancelled") => ModelResponse::text("上级已处理"),
            "team/check" => {
                tokens.send(cancel.clone()).unwrap();
                ModelResponse::tool_call("canvas.query_graph", json!({}))
            }
            _ => actions(vec![wait()]),
        },
        |request| {
            if request.tool == "canvas.query_graph" {
                assert_eq!(request.origin, Origin::Member("team/check".into()));
                rx.recv_timeout(Duration::from_secs(1)).unwrap().cancel();
                interrupted = true;
                return None;
            }
            Some(true)
        },
    );
    assert!(interrupted);
    assert!(
        session
            .agents()
            .iter()
            .any(|info| info.path == "team/check" && info.status == AgentStatus::Cancelled)
    );
    assert!(history(&session).join("\n").contains("主任务完成"));
}

#[test]
fn approved_root_writes_leave_member_snapshot_frozen_and_queries_check_abac() {
    let mut state = test_state();
    let mut session = Session::new(SessionId::generate());
    let initial = state.engine.nodes().len();
    let mut writes = 0;
    simulate(
        online(),
        &mut state,
        &mut session,
        move |path, req, _| match path {
            "lead" if result(req, "spawn_agent").is_none() => actions(vec![
                call(
                    "canvas.create_node",
                    json!({"text":"private-after-start","x":1,"y":2}),
                ),
                spawn("viewer"),
                wait(),
            ]),
            "lead" if received(req, "快照已核对") => ModelResponse::text("完成"),
            "lead" => actions(vec![wait()]),
            "viewer" if result(req, "canvas.query_graph").is_none() => {
                ModelResponse::tool_call("canvas.query_graph", json!({}))
            }
            "viewer" => {
                assert!(req.messages.iter().any(
                    |msg| matches!(msg, Message::ToolResult { name, ok: true, output, .. }
                    if name == "canvas.query_graph" && !output.contains("private-after-start"))
                ));
                ModelResponse::text("快照已核对")
            }
            _ => panic!("unexpected member"),
        },
        |request| {
            if request.tool == "canvas.create_node" {
                assert_eq!(request.origin, Origin::Main);
                writes += 1;
            }
            Some(true)
        },
    );
    assert_eq!(writes, 1);
    assert_eq!(state.engine.nodes().len(), initial + 1);
    assert!(history(&session).join("\n").contains("快照已核对"));
    use pg_agent_core::ToolDispatcher;
    let registry = Arc::new(base_tools(vec![super::tests::fake_plugin_tool()]));
    let snapshot = state.engine.document().clone();
    let tools = member_tools(registry.clone(), snapshot.clone());
    assert_eq!(tools.specs().len(), 1);
    for name in [
        "canvas.create_node",
        "canvas.undo",
        "plugin.test-plugin.echo",
    ] {
        assert!(!tools.allows(name, &json!({})));
        assert!(tools.execute(name, &json!({})).is_err());
    }
    let anonymous = HostTools::read_only(registry, snapshot, ActorId::new());
    assert!(anonymous.specs().is_empty());
    let error = anonymous
        .execute("canvas.query_graph", &json!({}))
        .unwrap_err();
    assert!(!error.to_string().contains("private-after-start"));
}

#[test]
fn offline_cannot_enter_collaboration_even_if_a_stale_control_requests_it() {
    let (events, rx) = async_channel::bounded(8);
    let mut session = Session::new(SessionId::generate());
    let turn = Turn {
        mode: Mode::Collaborate,
        ..Turn::default()
    };
    let port = Port::new(
        test_state().engine.document().clone(),
        events,
        CancellationToken::default(),
    );
    let error = turn
        .run_with("新建".into(), Point2D::ORIGIN, port, &mut session, |_| {
            panic!("offline connected")
        })
        .unwrap_err();
    assert!(error.to_string().contains("联网"));
    assert!(session.is_empty() && session.agents().is_empty() && rx.is_empty());
}
