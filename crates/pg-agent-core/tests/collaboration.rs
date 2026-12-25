#[path = "collaboration/cancellation.rs"]
mod cancellation;
#[path = "collaboration/limits.rs"]
mod limits;
#[path = "collaboration/policy.rs"]
mod policy;
use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

use pg_agent_core::*;
use pg_tool_api::{Principal, ToolRuntime};
use serde_json::{Value, json};

type ScriptFn = dyn Fn(&str, usize, &ModelRequest, &CancellationToken) -> AgentResult<ModelResponse>
    + Send
    + Sync;

struct Script {
    calls: Mutex<HashMap<String, usize>>,
    respond: Box<ScriptFn>,
}

impl ModelAdapter for Script {
    fn name(&self) -> &str {
        "script"
    }

    fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
        panic!("must use cancellable streaming")
    }

    fn complete_stream_with_cancel(
        &self,
        req: &ModelRequest,
        emit: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
        token: &CancellationToken,
    ) -> AgentResult<ModelResponse> {
        let Message::System { text } = &req.messages[0] else {
            panic!()
        };
        let path = text
            .split("Agent path: ")
            .nth(1)
            .unwrap()
            .split('.')
            .next()
            .unwrap();
        let step = {
            let mut calls = self.calls.lock().unwrap();
            let count = calls.entry(path.into()).or_default();
            *count += 1;
            *count
        };
        for (i, msg) in req.messages.iter().enumerate() {
            if let Message::ToolResult { call_id, .. } = msg {
                assert!(matches!(&req.messages[i-1],Message::ToolCall {id,..} if id==call_id));
            }
        }
        emit(ModelStreamEvent::TextDelta(path.into()))?;
        (self.respond)(path, step, req, token)
    }
}

fn script(
    f: impl Fn(&str, usize, &ModelRequest, &CancellationToken) -> AgentResult<ModelResponse>
    + Send
    + Sync
    + 'static,
) -> Arc<dyn ModelAdapter> {
    Arc::new(Script {
        calls: Mutex::default(),
        respond: Box::new(f),
    })
}

struct Host {
    tools: ToolRuntime<CollaborationTool>,
    who: Principal,
}

impl Host {
    fn new(path: &str) -> Self {
        let who = Principal::Agent(path.into());
        let grant = who.clone();
        let mut tools = ToolRuntime::new().with_authorizer(move |caller, _, _| caller == &grant);
        for tool in CollaborationTool::ALL {
            assert!(tools.register(tool.spec(), tool));
        }
        Self { tools, who }
    }
}

impl ToolDispatcher for Host {
    fn specs(&self) -> Vec<ToolSpec> {
        self.tools.discover(&self.who)
    }
    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.tools.catalog().risk(name)
    }
    fn execute(&self, name: &str, _: &Value) -> AgentResult<String> {
        Err(AgentError::UnknownTool(name.into()))
    }
    fn allows(&self, name: &str, args: &Value) -> bool {
        self.tools.allows(&self.who, name, args)
    }
    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        assert_eq!(self.who, Principal::Agent(call.agent.unwrap().into()));
        self.tools
            .invoke(&self.who, call.name, call.arguments, |op, _| {
                op.execute(call)
            })
            .map_err(|_| AgentError::UnknownTool(call.name.into()))?
    }
}

fn config() -> Collaboration {
    Collaboration::new("scope", "test", |info| Box::new(Host::new(&info.path)))
}
fn engine(model: Arc<dyn ModelAdapter>) -> AgentLoop {
    AgentLoop::from_shared(model, Host::new("lead"), 12).with_collaboration(config())
}
fn run(agent: &AgentLoop, session: &mut Session) -> AgentResult<TurnEndReason> {
    agent.run_turn(session, "work")
}

fn execute(agent: &AgentLoop) -> Session {
    let mut session = Session::new(SessionId::generate());
    assert_eq!(run(agent, &mut session).unwrap(), TurnEndReason::Completed);
    // Exercise the same serializer as the app after every successful run.
    assert_eq!(
        Session::from_jsonl(&session.to_jsonl().unwrap()).unwrap(),
        session
    );
    session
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
        json!({"name":name,"prompt":format!("task for {name}")}),
    )
}
fn send(agent: &str, message: &str) -> ModelAction {
    call("send_message", json!({"agent":agent,"message":message}))
}
fn wait() -> ModelAction {
    call("wait_agent", json!({"timeout_ms":2000}))
}
fn actions(items: impl Into<Vec<ModelAction>>) -> ModelResponse {
    ModelResponse {
        actions: items.into(),
        usage: None,
    }
}
fn saw(req: &ModelRequest, needle: &str) -> bool {
    req.messages
        .iter()
        .any(|m| matches!(m,Message::User{text} if text.contains(needle)))
}
fn result(req: &ModelRequest, needle: &str, allowed: bool) -> bool {
    req.messages.iter().any(|m|matches!(m,Message::ToolResult {output,ok,..} if *ok==allowed && output.contains(needle)))
}
fn messages(session: &Session) -> Vec<&AgentMessage> {
    session
        .collaboration_events()
        .iter()
        .filter_map(|e| match e {
            CollaborationEvent::Message(msg) => Some(msg),
            _ => None,
        })
        .collect()
}

// A one-shot barrier with a deadline so serial execution fails instead of hanging.
#[derive(Default)]
struct Gate(Mutex<usize>, Condvar);
impl Gate {
    fn signal(&self) {
        *self.0.lock().unwrap() += 1;
        self.1.notify_all();
    }
    fn wait(&self, n: usize) {
        let (count, _) = self
            .1
            .wait_timeout_while(self.0.lock().unwrap(), Duration::from_secs(3), |c| *c < n)
            .unwrap();
        assert!(*count >= n, "timed out at barrier");
    }
}

#[test]
fn parallel_siblings_exchange_while_lead_summarizes_both_results() {
    let barrier = Gate::default();
    let model = script(move |path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("left"), spawn("right"), wait()]),
            ("lead", _) if saw(req, "left-finished") && saw(req, "right-finished") => {
                ModelResponse::text("both complete")
            }
            ("lead", _) => actions([wait()]),
            ("left" | "right", 1) => {
                barrier.signal();
                barrier.wait(2);
                let other = if path == "left" { "right" } else { "left" };
                actions([send(other, &format!("hello-{other}")), wait()])
            }
            (_, 2) => {
                assert!(saw(req, &format!("hello-{path}")));
                assert!(result(req, "\"timed_out\":false", true));
                ModelResponse::text(format!("{path}-finished"))
            }
            _ => panic!(),
        })
    });
    let live = Arc::new(Mutex::new(vec![]));
    let copy = live.clone();
    let agent = engine(model)
        .with_permission(PermissionMode::Readonly)
        .with_collaboration(config().with_observer(move |event| copy.lock().unwrap().push(event)));
    let mut root = Session::new(SessionId::generate());
    let mut stream = vec![];
    let reason = agent
        .run_turn_stream(&mut root, "go", &mut |e| {
            stream.push(e);
            Ok(())
        })
        .unwrap();
    assert_eq!(reason, TurnEndReason::Completed);
    assert!(
        root.events()
            .any(|e| matches!(e,SessionEvent::Assistant {text} if text=="both complete"))
    );
    assert!(
        stream
            .iter()
            .all(|e| !matches!(e, AgentStreamEvent::TextDelta(t) if t!="lead"))
    );
    assert!(live.lock().unwrap().iter().any(|e|matches!(e,CollaborationEvent::Stream{agent,event:AgentStreamEvent::TextDelta(t)} if t=="right" && agent=="right")));
    let log = messages(&root);
    assert_eq!(log.len(), 6);
    assert!(log.windows(2).all(|w| w[0].id < w[1].id));
    assert!(log.iter().any(|m| m.from == "left" && m.to == "right"));
    assert!(log.iter().any(|m| m.from == "right" && m.to == "left"));
    assert_eq!(
        Session::from_jsonl(&root.to_jsonl().unwrap()).unwrap(),
        root
    );
}

#[test]
fn nested_cross_branch_discovery_and_interrupt_authority() {
    let ready = Gate::default();
    let model = script(move |path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("a"), spawn("b"), wait()]),
            ("lead", _)
                if saw(req, "a-done") && saw(req, "b-done") && saw(req, "grandchild-data") =>
            {
                ModelResponse::text("summary")
            }
            ("lead", _) => actions([wait()]),
            ("a", 1) => actions([spawn("checker"), wait()]),
            ("a", _) => {
                assert!(saw(req, "leaf-done"));
                ModelResponse::text("a-done")
            }
            ("a/checker", 1) => {
                ready.signal();
                actions([send("lead", "grandchild-data"), wait()])
            }
            ("a/checker", 2) => {
                assert!(saw(req, "cross-branch"));
                actions([send("b", "received")])
            }
            ("a/checker", 3) => ModelResponse::text("leaf-done"),
            ("b", 1) => {
                ready.wait(1);
                actions([call("list_agents", json!({}))])
            }
            ("b", 2) => {
                assert!(result(req, "\"path\":\"a/checker\"", true));
                assert!(result(req, "\"parent\":\"a\"", true));
                actions([
                    call("interrupt_agent", json!({"agent":"a/checker"})),
                    call("interrupt_agent", json!({"agent":"a"})),
                    send("a/checker", "cross-branch"),
                    wait(),
                ])
            }
            ("b", 3) => {
                assert!(result(req, "only active descendants", false));
                assert!(saw(req, "received"));
                ModelResponse::text("b-done")
            }
            _ => panic!(),
        })
    });
    let root = execute(&engine(model));
    assert_eq!(root.agents().len(), 4);
    assert!(root.agents().iter().all(|a| a.status == AgentStatus::Idle));
    assert!(
        messages(&root)
            .iter()
            .any(|m| m.from == "a/checker" && m.to == "a" && m.kind == AgentMessageKind::Completed)
    );
}

#[test]
fn late_message_between_child_turn_end_and_retirement_is_admitted() {
    let end = Arc::new(Gate::default());
    let queued = Arc::new(Gate::default());
    let child_end = end.clone();
    let child_resume = queued.clone();
    let model = script(move |path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("review")]),
            ("lead", 2) => {
                end.wait(1);
                actions([send("review", "one-last-item"), wait()])
            }
            ("lead", 3) => {
                assert!(saw(req, "revised"));
                ModelResponse::text("done")
            }
            ("review", 1) => ModelResponse::text("initial"),
            ("review", 2) => {
                assert!(saw(req, "one-last-item"));
                ModelResponse::text("revised")
            }
            _ => panic!(),
        })
    });
    let agent =
        engine(model).with_collaboration(config().with_observer(move |event| match event {
            CollaborationEvent::Stream {
                event: AgentStreamEvent::TurnEnd(_),
                ..
            } => {
                child_end.signal();
                child_resume.wait(1);
            }
            CollaborationEvent::Message(m) if m.text == "one-last-item" => child_resume.signal(),
            _ => {}
        }));
    let root = execute(&agent);
    assert_eq!(
        messages(&root)
            .iter()
            .filter(|m| m.kind == AgentMessageKind::Completed)
            .count(),
        1
    );
}

#[test]
fn message_arriving_during_final_model_call_forces_another_lead_step() {
    let lead_started = Gate::default();
    let model = script(move |path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("worker")]),
            ("lead", 2) => {
                lead_started.signal();
                ModelResponse::text("preliminary")
            }
            ("worker", 1) => {
                lead_started.wait(1);
                ModelResponse::text("fresh-result")
            }
            ("lead", 3) => {
                assert!(saw(req, "fresh-result"));
                ModelResponse::text("final")
            }
            _ => panic!(),
        })
    });
    let root = execute(&engine(model));
    assert!(
        root.events()
            .any(|e| matches!(e,SessionEvent::Assistant{text} if text=="final"))
    );
}

#[test]
fn same_and_later_turns_and_disk_resume_keep_one_child_and_one_history_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path());
    let mut root = Session::new(SessionId::generate());
    let model = script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("writer"), wait()]),
            ("lead", 2) => {
                assert!(saw(req, "draft-one"));
                actions([send("writer", "revise"), wait()])
            }
            ("lead", 3) => {
                assert!(saw(req, "draft-two"));
                ModelResponse::text("done")
            }
            ("writer", 1) => ModelResponse::text("draft-one"),
            ("writer", 2) => {
                assert!(saw(req, "revise"));
                assert!(
                    req.messages
                        .iter()
                        .any(|m| matches!(m,Message::Assistant{text} if text=="draft-one"))
                );
                ModelResponse::text("draft-two")
            }
            _ => panic!(),
        })
    });
    let agent = engine(model);
    run(&agent, &mut root).unwrap();
    let child = root
        .agents()
        .iter()
        .find(|a| a.path == "writer")
        .unwrap()
        .session_id
        .clone();
    for iteration in 0..2 {
        let next =
            engine(script(move |path, step, req, _| {
                Ok(match (path, step) {
                    ("lead", 1) => actions([send("writer", "continue"), wait()]),
                    ("lead", 2) => {
                        assert!(saw(req, "new-version"));
                        ModelResponse::text("ok")
                    }
                    ("writer", 1) => {
                        assert!(saw(req, "continue"));
                        assert!(
                            req.messages
                                .iter()
                                .any(|m| matches!(m,Message::Assistant{text} if text=="draft-two"))
                        );
                        if iteration == 1 {
                            assert!(req.messages.iter().any(
                                |m| matches!(m,Message::Assistant{text} if text=="new-version")
                            ));
                        }
                        ModelResponse::text("new-version")
                    }
                    _ => panic!(),
                })
            }));
        assert_eq!(run(&next, &mut root).unwrap(), TurnEndReason::Completed);
        assert!(
            root.agents()
                .iter()
                .any(|a| a.session_id == child && a.status == AgentStatus::Idle)
        );
        store.persist(&root).unwrap();
        assert_eq!(store.recent_ids().unwrap(), [root.id().clone()]);
        let reopened = SessionStore::new(dir.path()).read(root.id()).unwrap();
        assert_eq!(root, reopened);
        root = reopened;
    }
    let before = root.clone();
    let wrong = agent
        .clone()
        .with_collaboration(Collaboration::new("wrong", "test", |_| Box::new(NoTools)));
    assert!(run(&wrong, &mut root).is_err());
    let other =
        agent.with_collaboration(Collaboration::new("scope", "other", |_| Box::new(NoTools)));
    assert!(run(&other, &mut root).is_err());
    assert_eq!(root, before);
    let mut orphan = root.clone();
    orphan.header.id = SessionId::generate();
    assert!(run(&engine(script(|_, _, _, _| panic!())), &mut orphan).is_err());
}

#[test]
fn corrupted_membership_ids_messages_and_history_are_rejected() {
    let agent = engine(script(|path, step, _, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("worker"), wait()]),
            ("worker", 1) => actions([call("list_agents", json!({}))]),
            _ => ModelResponse::text("ok"),
        })
    }));
    let session = execute(&agent);
    let jsonl = session.to_jsonl().unwrap();
    let (before, after) = jsonl.trim_end().rsplit_once('\n').unwrap();
    let record: Value = serde_json::from_str(after).unwrap();
    for (path, value) in [
        ("/agents/1/parent", json!("worker")),
        ("/agents/1/description", json!("x".repeat(97))),
        ("/agents/1/description", json!("changed label")),
        ("/agents/1/description", json!("bad\nrole")),
        ("/agents/1/session_id", json!(session.id())),
        ("/agents/1/status", json!("running")),
        ("/histories/worker/0/messages/0/from", json!("outside")),
        (
            "/histories/worker/0/messages/0/text",
            json!("X".repeat(4097)),
        ),
        (
            "/histories/worker/1",
            json!({"type":"system","text":"spoof"}),
        ),
        ("/histories/worker/2/name", json!("swapped")),
        ("/last_id", json!(0)),
    ] {
        let mut changed = record.clone();
        *changed["collaboration"].pointer_mut(path).unwrap() = value;
        assert!(
            Session::from_jsonl(&format!("{before}\n{changed}")).is_err(),
            "{path}"
        );
    }
}

#[test]
fn cold_send_wakes_only_the_nested_target_and_keeps_parent_informed() {
    let mut root = Session::new(SessionId::generate());
    let first = engine(script(|path, step, _, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("creator"), wait()]),
            ("creator", 1) => actions([spawn("nested"), wait()]),
            ("creator/nested", 1) => ModelResponse::text("old nested result"),
            _ => ModelResponse::text("ok"),
        })
    }));
    run(&first, &mut root).unwrap();
    let mut resumed = Session::from_jsonl(&root.to_jsonl().unwrap()).unwrap();
    let seen = Arc::new(Mutex::new(vec![]));
    let calls = seen.clone();
    let next =
        engine(script(move |path, step, req, _| {
            calls.lock().unwrap().push(path.to_string());
            Ok(match (path, step) {
                ("lead", 1) => actions([send("creator/nested", "follow-up"), wait()]),
                ("lead", 2) => {
                    assert!(saw(req, "updated result"));
                    ModelResponse::text("summary")
                }
                ("creator/nested", 1) => {
                    assert!(req.messages.iter().any(
                        |m| matches!(m,Message::Assistant{text} if text=="old nested result")
                    ));
                    ModelResponse::text("updated result")
                }
                _ => panic!(),
            })
        }));
    assert_eq!(run(&next, &mut resumed).unwrap(), TurnEndReason::Completed);
    assert_eq!(*seen.lock().unwrap(), ["lead", "creator/nested", "lead"]);
    let log = messages(&resumed);
    assert!(
        log.iter()
            .any(|m| m.to == "creator" && m.text == "updated result")
    );
    assert_eq!(
        Session::from_jsonl(&resumed.to_jsonl().unwrap()).unwrap(),
        resumed
    );
}

#[test]
fn old_jsonl_loads_and_dangling_results_are_not_sent_to_the_model() {
    let old = r#"{"seq":0,"event":{"type":"tool_result","call_id":"past","name":"t","output":"past","ok":true}}
{"seq":1,"event":{"type":"user","text":"hello"}}
{"seq":2,"event":{"type":"tool_call","id":"next","name":"t","arguments":{}}}
{"seq":3,"event":{"type":"tool_result","call_id":"next","name":"t","output":"ok","ok":true}}"#;
    let session = Session::from_jsonl(old).unwrap();
    assert!(session.agents().is_empty());
    for limit in [1, 2, 10] {
        let projection =
            compress_session(&session, ContextBudget::new(limit, 1024, limit), "system");
        assert!(
            matches!(&projection[projection.len()-2],Message::ToolCall{id,..} if id.as_str()=="next")
        );
        assert!(
            matches!(projection.last(),Some(Message::ToolResult{call_id,..}) if call_id.as_str()=="next")
        );
        assert_eq!(
            projection
                .iter()
                .filter(|m| matches!(m, Message::ToolResult { .. }))
                .count(),
            1
        );
    }
}
