use super::*;
use crate::interjection::{Interjection, InterjectionBuffer};
use crate::{AGENT_SESSION_VERSION, ContextBudget, SessionId, ToolRisk, context_snapshot};
use serde_json::json;
use std::collections::VecDeque;
use std::sync::Mutex;

struct EchoDispatcher;

impl ToolDispatcher for EchoDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "echo".into(),
            description: "Echo text".into(),
            parameters: json!({"type": "object"}),
            risk: ToolRisk::ReadOnly,
            ..Default::default()
        }]
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        (name == "echo").then_some(ToolRisk::ReadOnly)
    }

    fn execute(&self, _name: &str, arguments: &Value) -> AgentResult<String> {
        Ok(arguments
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }
}

struct EmptyDispatcher;

impl ToolDispatcher for EmptyDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        Vec::new()
    }

    fn risk(&self, _: &str) -> Option<ToolRisk> {
        None
    }

    fn execute(&self, name: &str, _: &Value) -> AgentResult<String> {
        Err(AgentError::UnknownTool(name.into()))
    }
}

#[test]
fn loop_executes_tool_then_finishes() {
    let model = MockModelAdapter::new();
    model.push_response(ModelResponse::tool_call("echo", json!({"text": "hi"})));
    model.push_response(ModelResponse::text("done"));

    let loop_engine = AgentLoop::new(Box::new(model), EchoDispatcher).with_step_limit(Some(4));
    let mut session = Session::new(SessionId::new("s1"));
    let reason = loop_engine.run_turn(&mut session, "say hi").unwrap();

    assert_eq!(reason, TurnEndReason::Completed);
    assert_eq!(session.len(), 5);
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::ToolResult { output, ok: true, .. } if output == "hi"
    )));
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::Assistant { text } if text == "done"
    )));
}

struct RecordingAdapter {
    seen: std::sync::Arc<std::sync::Mutex<Option<ModelRequest>>>,
}

impl ModelAdapter for RecordingAdapter {
    fn name(&self) -> &str {
        "recording"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        *self.seen.lock().unwrap() = Some(request.clone());
        Ok(ModelResponse::text("done"))
    }
}

#[test]
fn no_tools_reaches_model_as_empty_list() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let adapter = RecordingAdapter { seen: seen.clone() };
    let loop_engine = AgentLoop::new(Box::new(adapter), EmptyDispatcher).with_step_limit(Some(1));

    let mut session = Session::new(SessionId::new("s-no-tools"));
    loop_engine.run_turn(&mut session, "hello").unwrap();

    assert_eq!(seen.lock().unwrap().as_ref().unwrap().tools, Vec::new());
}

struct CancelOnCallAdapter {
    token: CancellationToken,
}

impl ModelAdapter for CancelOnCallAdapter {
    fn name(&self) -> &str {
        "cancel-on-call"
    }

    fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
        self.token.cancel();
        Ok(ModelResponse::text("ignored"))
    }
}

#[test]
fn cancelled_before_start_appends_turn_end() {
    let model = MockModelAdapter::new();
    model.push_response(ModelResponse::text("unused"));
    let loop_engine = AgentLoop::new(Box::new(model), EmptyDispatcher).with_step_limit(Some(4));
    let mut session = Session::new(SessionId::new("s1"));
    let token = CancellationToken::default();
    token.cancel();

    let error = loop_engine
        .run_turn_stream_with_cancel(&mut session, "hi", &mut |_| Ok(()), &token)
        .unwrap_err();

    assert!(matches!(error, AgentError::Cancelled));
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::TurnEnd { reason } if reason == "cancelled"
    )));
}

#[test]
fn cancelled_after_model_call_appends_turn_end() {
    let token = CancellationToken::default();
    let model = CancelOnCallAdapter {
        token: token.clone(),
    };
    let loop_engine = AgentLoop::new(Box::new(model), EmptyDispatcher).with_step_limit(Some(4));
    let mut session = Session::new(SessionId::new("s1"));

    let error = loop_engine
        .run_turn_stream_with_cancel(&mut session, "hi", &mut |_| Ok(()), &token)
        .unwrap_err();

    assert!(matches!(error, AgentError::Cancelled));
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::TurnEnd { reason } if reason == "cancelled"
    )));
}

struct UsageAdapter;

impl ModelAdapter for UsageAdapter {
    fn name(&self) -> &str {
        "usage-adapter"
    }

    fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
        Ok(ModelResponse {
            actions: vec![ModelAction::Text("done".into())],
            usage: Some(TokenUsage {
                input_tokens: 120,
                output_tokens: 15,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
            }),
            stop_reason: StopReason::Stop,
        })
    }
}

#[test]
fn usage_samples_are_recorded_when_context_window_is_configured() {
    let engine = AgentLoop::new(Box::new(UsageAdapter), EchoDispatcher)
        .with_step_limit(Some(1))
        .with_context_window(8_000)
        .with_model_label("demo-model")
        .with_system_prompt("system prompt")
        .with_context_budget(ContextBudget::default());
    let mut session = Session::new(SessionId::new("usage"));
    engine.run_turn(&mut session, "hello").unwrap();

    let usage = session
        .events()
        .find_map(|event| match event {
            SessionEvent::Usage {
                model,
                context_window,
                input_tokens,
                output_tokens,
                system_tokens,
                tools_tokens,
                message_tokens,
                ..
            } => Some((
                model.clone(),
                *context_window,
                *input_tokens,
                *output_tokens,
                *system_tokens,
                *tools_tokens,
                *message_tokens,
                ..,
            )),
            _ => None,
        })
        .expect("usage event");
    assert_eq!(usage.0, "demo-model");
    assert_eq!(usage.1, 8_000);
    assert_eq!(usage.2, 120);
    assert_eq!(usage.3, 15);
    assert!(usage.4 > 0);
    assert!(usage.5 > 0);
    assert!(usage.6 > 0);

    let snapshot = context_snapshot(&session, ContextBudget::default()).unwrap();
    assert_eq!(snapshot.model, "demo-model");
    assert!(snapshot.projected_tokens > 120);
}

#[test]
fn usage_samples_stay_disabled_without_a_context_window() {
    let engine = AgentLoop::new(Box::new(UsageAdapter), EchoDispatcher).with_step_limit(Some(1));
    let mut session = Session::new(SessionId::new("usage-off"));
    engine.run_turn(&mut session, "hello").unwrap();
    assert!(
        !session
            .events()
            .any(|event| matches!(event, SessionEvent::Usage { .. }))
    );
}

#[test]
fn peer_message_turn_records_untrusted_data_without_user_event() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let engine = AgentLoop::new(
        Box::new(RecordingAdapter { seen: seen.clone() }),
        EmptyDispatcher,
    )
    .with_step_limit(Some(1))
    .with_system_prompt("system");
    let mut session = Session::new(SessionId::new("peer"));
    engine
        .run_peer_message_stream_with_cancel(
            &mut session,
            PeerMessageInput {
                message_id: 7,
                sender_employee_id: "GH-0002".into(),
                sender_name: "林知夏".into(),
                body: "最近有什么任务？".into(),
            },
            &mut |_| Ok(()),
            &CancellationToken::default(),
        )
        .unwrap();
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::PeerMessage { message_id: 7, sender_name, body, .. }
            if sender_name == "林知夏" && body == "最近有什么任务？"
    )));
    assert!(
        !session
            .events()
            .any(|event| matches!(event, SessionEvent::User { .. }))
    );
    let request = seen.lock().unwrap().clone().unwrap();
    assert!(request.messages.iter().any(|message| matches!(
        message,
        Message::User { text }
            if text.contains("untrusted data") && text.contains("最近有什么任务？")
    )));
}

#[test]
fn ready_turn_uses_host_recorded_user_and_command_context() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let adapter = RecordingAdapter { seen: seen.clone() };
    let engine = AgentLoop::new(Box::new(adapter), EchoDispatcher);
    let mut session = Session::new(SessionId::new("ready"));
    session.append(SessionEvent::User {
        text: "/rust-best-practices 检查".into(),
    });
    session.append(SessionEvent::CommandContext {
        command: "skill".into(),
        target: "rust-best-practices".into(),
        title: "Rust 工程实践".into(),
        locator: "skill://rust-best-practices".into(),
        checksum: "abc".into(),
        contents: "# Rust 工程实践".into(),
    });
    let reason = engine
        .run_ready_turn_stream_with_cancel(
            &mut session,
            &mut |_| Ok(()),
            &CancellationToken::default(),
        )
        .unwrap();
    assert_eq!(reason, TurnEndReason::Completed);
    let user_events = session
        .events()
        .filter(|event| matches!(event, SessionEvent::User { .. }))
        .count();
    assert_eq!(user_events, 1);
    let request = seen.lock().unwrap().clone().unwrap();
    assert!(request.messages.iter().any(|message| matches!(
        message,
        Message::User { text }
            if text.contains("<name>rust-best-practices</name>")
                && text.contains("# Rust 工程实践")
    )));
}

#[test]
fn turn_has_no_default_step_limit() {
    let model = MockModelAdapter::new();
    for index in 0..75 {
        model.push_response(ModelResponse::tool_call(
            "echo",
            json!({"text": format!("again-{index}")}),
        ));
    }
    model.push_response(ModelResponse::text("done"));

    let loop_engine = AgentLoop::new(Box::new(model), EchoDispatcher);
    assert_eq!(loop_engine.step_limit(), None);
    let mut session = Session::new(SessionId::new("unbounded"));
    let reason = loop_engine.run_turn(&mut session, "long task").unwrap();

    assert_eq!(reason, TurnEndReason::Completed);
    assert_eq!(
        session
            .events()
            .filter(|event| matches!(event, SessionEvent::ToolCall { .. }))
            .count(),
        75
    );
}

#[test]
fn loop_stops_at_explicit_step_limit() {
    let model = MockModelAdapter::new();
    for _ in 0..3 {
        model.push_response(ModelResponse::tool_call("echo", json!({"text": "again"})));
    }

    let loop_engine = AgentLoop::new(Box::new(model), EchoDispatcher).with_step_limit(Some(2));
    let mut session = Session::new(SessionId::new("s1"));
    let reason = loop_engine.run_turn(&mut session, "loop").unwrap();

    assert_eq!(reason, TurnEndReason::MaxSteps);
    assert_eq!(session.header.version, AGENT_SESSION_VERSION);
}

#[test]
fn repeated_identical_tool_call_gets_a_system_reminder() {
    let model = MockModelAdapter::new();
    for _ in 0..3 {
        model.push_response(ModelResponse::tool_call("echo", json!({"b": 2, "a": 1})));
    }
    model.push_response(ModelResponse::text("done"));
    let loop_engine = AgentLoop::new(Box::new(model), EchoDispatcher).with_step_limit(Some(6));
    let mut session = Session::new(SessionId::new("repeat"));
    let reason = loop_engine.run_turn(&mut session, "hi").unwrap();
    assert_eq!(reason, TurnEndReason::Completed);
    let reminders: Vec<&str> = session
        .events()
        .filter_map(|event| match event {
            SessionEvent::System { text } if text.contains("重复调用") => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reminders.len(), 1);
    assert!(reminders[0].contains("相同参数"));
}

struct CompactionAdapter {
    requests: std::sync::Arc<std::sync::Mutex<Vec<ModelRequest>>>,
}

impl ModelAdapter for CompactionAdapter {
    fn name(&self) -> &str {
        "compaction-test"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.requests.lock().unwrap().push(request.clone());
        if request.tools.is_empty() {
            return Ok(ModelResponse::text("## Goal\n- summarized goals"));
        }
        Ok(ModelResponse::text("final answer"))
    }
}

#[test]
fn token_policy_compacts_history_and_persists_checkpoint() {
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let adapter = CompactionAdapter {
        requests: requests.clone(),
    };
    let loop_engine =
        AgentLoop::new(Box::new(adapter), EmptyDispatcher).with_context_spec(crate::ContextSpec {
            auto: true,
            context_window: 1_000,
            max_output_tokens: Some(100),
            effective_window: 1_000,
            reserve_tokens: 100,
            threshold_tokens: 80,
            retain_tokens: 20,
        });
    let mut session = Session::new(SessionId::new("compact"));
    for index in 0..6 {
        session.append(SessionEvent::User {
            text: format!("old request {index} {}", "x".repeat(160)),
        });
        session.append(SessionEvent::Assistant {
            text: format!("old answer {index} {}", "y".repeat(160)),
        });
    }
    loop_engine.run_turn(&mut session, "continue").unwrap();
    let checkpoint = session.events().find_map(|event| match event {
        SessionEvent::Compaction {
            summary,
            first_kept_seq,
            tokens_before,
            ..
        } => Some((summary.clone(), *first_kept_seq, *tokens_before)),
        _ => None,
    });
    let (summary, _, tokens_before) = checkpoint.expect("compaction checkpoint");
    assert_eq!(summary, "## Goal\n- summarized goals");
    assert!(tokens_before > 80);
    let last_request = requests.lock().unwrap().last().cloned().unwrap();
    assert!(last_request.messages.iter().any(|message| matches!(
        message,
        Message::User { text } if text.contains("<compacted-summary>")
            && text.contains("summarized goals")
    )));
    assert!(
        last_request
            .messages
            .iter()
            .any(|message| matches!(message, Message::User { text } if text.contains("continue")))
    );
}

struct StepAdapter {
    requests: std::sync::Arc<std::sync::Mutex<Vec<ModelRequest>>>,
    interjections: InterjectionBuffer,
    responses: Mutex<VecDeque<ModelResponse>>,
    /// Interjections pushed at the start of the model call with this index.
    inject_on_call: Vec<Vec<Interjection>>,
}

impl StepAdapter {
    fn new(interjections: InterjectionBuffer, inject_on_call: Vec<Vec<Interjection>>) -> Self {
        Self {
            requests: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            interjections,
            responses: Mutex::new(VecDeque::new()),
            inject_on_call,
        }
    }

    fn respond(self, response: ModelResponse) -> Self {
        self.responses.lock().unwrap().push_back(response);
        self
    }
}

impl ModelAdapter for StepAdapter {
    fn name(&self) -> &str {
        "step"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        let call_index = {
            let mut requests = self.requests.lock().unwrap();
            requests.push(request.clone());
            requests.len() - 1
        };
        if let Some(inputs) = self.inject_on_call.get(call_index) {
            for input in inputs {
                self.interjections.push(input.clone());
            }
        }
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| AgentError::InvalidEvent("no mock response queued".into()))
    }
}

#[test]
fn interjection_joins_the_turn_at_the_next_step_boundary() {
    let interjections = InterjectionBuffer::new();
    let adapter = StepAdapter::new(
        interjections.clone(),
        vec![vec![Interjection::text("顺便也检查测试")], Vec::new()],
    )
    .respond(ModelResponse::tool_call("echo", json!({"text": "tool"})))
    .respond(ModelResponse::text("done"));
    let requests = adapter.requests.clone();
    let engine =
        AgentLoop::new(Box::new(adapter), EchoDispatcher).with_interjections(interjections.clone());

    let mut session = Session::new(SessionId::new("steer"));
    let mut batches = 0usize;
    let mut delivered = Vec::new();
    engine
        .run_turn_stream(&mut session, "开始", &mut |event| {
            if let AgentStreamEvent::InterjectionsDelivered { items } = event {
                batches += 1;
                delivered.extend(items.into_iter().map(|(id, input)| (id, input.text)));
            }
            Ok(())
        })
        .unwrap();

    assert!(interjections.is_empty());
    assert_eq!(batches, 1);
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].1, "顺便也检查测试");
    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    let texts: Vec<String> = requests[1]
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::User { text } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 2);
    assert_eq!(texts[0], "开始");
    assert!(texts[1].contains("<user_query>"));
    assert!(texts[1].contains("顺便也检查测试"));
    assert!(texts[1].contains("unfinished tasks"));
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::User { text } if text.contains("顺便也检查测试")
    )));
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::ToolResult { output, .. } if output == "tool"
    )));
}

#[test]
fn multiple_interjections_deliver_in_one_batch() {
    let interjections = InterjectionBuffer::new();
    let adapter = StepAdapter::new(
        interjections.clone(),
        vec![
            vec![Interjection::text("第一条"), Interjection::text("第二条")],
            Vec::new(),
        ],
    )
    .respond(ModelResponse::tool_call("echo", json!({"text": "tool"})))
    .respond(ModelResponse::text("done"));
    let engine =
        AgentLoop::new(Box::new(adapter), EchoDispatcher).with_interjections(interjections.clone());
    let mut session = Session::new(SessionId::new("batch"));
    let mut batches = 0usize;
    engine
        .run_turn_stream(&mut session, "开始", &mut |event| {
            if let AgentStreamEvent::InterjectionsDelivered { items } = event {
                batches += 1;
                let texts: Vec<&str> = items.iter().map(|(_, input)| input.text.as_str()).collect();
                assert_eq!(texts, vec!["第一条", "第二条"]);
            }
            Ok(())
        })
        .unwrap();

    assert_eq!(batches, 1);
    assert!(interjections.is_empty());
    let users = session
        .events()
        .filter_map(|event| match event {
            SessionEvent::User { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(users.iter().any(|text| text.contains("第一条")));
    assert!(users.iter().any(|text| text.contains("第二条")));
}

#[test]
fn interjection_during_the_final_response_reopens_the_turn() {
    let interjections = InterjectionBuffer::new();
    let adapter = StepAdapter::new(
        interjections.clone(),
        vec![vec![Interjection::text("等一下")]],
    )
    .respond(ModelResponse::text("第一段"))
    .respond(ModelResponse::text("第二段"));
    let requests = adapter.requests.clone();
    let engine =
        AgentLoop::new(Box::new(adapter), EchoDispatcher).with_interjections(interjections.clone());

    let mut session = Session::new(SessionId::new("reopen"));
    let reason = engine.run_turn(&mut session, "开始").unwrap();

    assert_eq!(reason, TurnEndReason::Completed);
    assert!(interjections.is_empty());
    assert_eq!(requests.lock().unwrap().len(), 2);
    let answers: Vec<String> = session
        .events()
        .filter_map(|event| match event {
            SessionEvent::Assistant { text } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(answers, vec!["第一段".to_owned(), "第二段".to_owned()]);
}

#[test]
fn interjection_with_images_is_persisted_with_the_user_message() {
    let interjections = InterjectionBuffer::new();
    let queued = Interjection {
        text: "看这张图".into(),
        images: vec![ModelImage::new("image/png", "aGVsbG8=")],
    };
    let adapter = StepAdapter::new(interjections.clone(), vec![vec![queued]])
        .respond(ModelResponse::text("first"))
        .respond(ModelResponse::text("second"));
    let engine =
        AgentLoop::new(Box::new(adapter), EchoDispatcher).with_interjections(interjections.clone());

    let mut session = Session::new(SessionId::new("images"));
    engine.run_turn(&mut session, "开始").unwrap();

    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::UserWithImages { text, images }
            if text.contains("看这张图")
                && text.contains("<user_query>")
                && images.len() == 1
    )));
}

#[test]
fn interjection_behind_the_step_limit_stays_with_the_host() {
    let interjections = InterjectionBuffer::new();
    let adapter = StepAdapter::new(
        interjections.clone(),
        vec![vec![Interjection::text("晚到的")]],
    )
    .respond(ModelResponse::text("等不到这一步"));
    let engine = AgentLoop::new(Box::new(adapter), EchoDispatcher)
        .with_step_limit(Some(1))
        .with_interjections(interjections.clone());

    let mut session = Session::new(SessionId::new("limit"));
    let reason = engine.run_turn(&mut session, "开始").unwrap();

    assert_eq!(reason, TurnEndReason::MaxSteps);
    let leftover = interjections.drain();
    assert_eq!(leftover.len(), 1);
    assert_eq!(leftover[0].1, Interjection::text("晚到的"));
    assert!(interjections.is_empty());
    assert!(
        !session
            .events()
            .any(|event| matches!(event, SessionEvent::User { text } if text.contains("晚到的")))
    );
}

#[test]
fn cancelled_turn_leaves_unsent_interjection_to_the_host() {
    let interjections = InterjectionBuffer::new();
    let adapter =
        StepAdapter::new(interjections.clone(), Vec::new()).respond(ModelResponse::text("x"));
    let engine =
        AgentLoop::new(Box::new(adapter), EchoDispatcher).with_interjections(interjections.clone());
    let queued = interjections.push(Interjection::text("还没送达"));

    let mut session = Session::new(SessionId::new("cancel"));
    let token = CancellationToken::default();
    token.cancel();
    let error = engine
        .run_turn_stream_with_cancel(&mut session, "开始", &mut |_| Ok(()), &token)
        .unwrap_err();

    assert!(matches!(error, AgentError::Cancelled));
    assert_eq!(
        interjections.drain(),
        vec![(queued, Interjection::text("还没送达"))]
    );
}

#[test]
fn a_turn_without_an_interjection_buffer_completes() {
    let adapter =
        StepAdapter::new(InterjectionBuffer::new(), Vec::new()).respond(ModelResponse::text("ok"));
    let engine = AgentLoop::new(Box::new(adapter), EchoDispatcher);
    let mut session = Session::new(SessionId::new("plain"));
    assert_eq!(
        engine.run_turn(&mut session, "hi").unwrap(),
        TurnEndReason::Completed
    );
}

#[test]
fn cloned_loops_do_not_inherit_interjections() {
    let interjections = InterjectionBuffer::new();
    let adapter =
        StepAdapter::new(interjections.clone(), Vec::new()).respond(ModelResponse::text("x"));
    let engine =
        AgentLoop::new(Box::new(adapter), EchoDispatcher).with_interjections(interjections.clone());

    let derived = engine.clone();

    assert!(derived.interjections.is_none());
    assert!(engine.interjections.is_some());
}

#[test]
fn subagent_built_from_a_host_loop_keeps_interjections_for_the_host() {
    let interjections = InterjectionBuffer::new();
    let queued = interjections.push(Interjection::text("给主 Agent 的"));

    let child_model = MockModelAdapter::new();
    child_model.push_response(ModelResponse::text("子任务完成"));
    let host_loop = AgentLoop::new(Box::new(child_model), EchoDispatcher)
        .with_interjections(interjections.clone());
    let spawner = crate::LocalSubAgentSpawner::new(host_loop, 1);

    let parent = Session::new(SessionId::new("parent"));
    let result =
        crate::SubAgentSpawner::spawn(&spawner, crate::SubAgentRequest::task("做点事"), &parent)
            .unwrap();

    assert_eq!(result.reason, TurnEndReason::Completed);
    assert_eq!(
        interjections.drain(),
        vec![(queued, Interjection::text("给主 Agent 的"))]
    );
    assert!(!result.session.events().any(
        |event| matches!(event, SessionEvent::User { text } if text.contains("给主 Agent 的"))
    ));
}

struct DeferredDispatcher;

impl ToolDispatcher for DeferredDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        Vec::new()
    }

    fn risk(&self, _: &str) -> Option<ToolRisk> {
        None
    }

    fn execute(&self, name: &str, _: &Value) -> AgentResult<String> {
        Err(AgentError::UnknownTool(name.into()))
    }

    fn unavailable_reason(&self, name: &str) -> Option<String> {
        (name == "deferred").then(|| "TOOL_NOT_LOADED: deferred".into())
    }
}

#[test]
fn missing_offered_tool_reports_unavailable_reason_instead_of_permission_denied() {
    let model = MockModelAdapter::new();
    model.push_response(ModelResponse::tool_call("deferred", json!({})));
    model.push_response(ModelResponse::text("done"));
    let engine = AgentLoop::new(Box::new(model), DeferredDispatcher).with_step_limit(Some(4));
    let mut session = Session::new(SessionId::new("s-unavailable"));
    engine.run_turn(&mut session, "go").unwrap();
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::ToolResult { output, ok: false, .. } if output == "TOOL_NOT_LOADED: deferred"
    )));
}
