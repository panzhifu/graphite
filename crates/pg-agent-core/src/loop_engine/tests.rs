use super::*;
use crate::{AGENT_SESSION_VERSION, ContextBudget, SessionId, ToolRisk, context_snapshot};
use serde_json::json;

struct EchoDispatcher;

impl ToolDispatcher for EchoDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "echo".into(),
            description: "Echo text".into(),
            parameters: json!({"type": "object"}),
            risk: ToolRisk::ReadOnly,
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
fn turn_runs_without_a_built_in_step_limit() {
    let model = MockModelAdapter::new();
    for _ in 0..40 {
        model.push_response(ModelResponse::tool_call("echo", json!({"text": "again"})));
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
        40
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
        } => Some((summary.clone(), *first_kept_seq, *tokens_before)),
        _ => None,
    });
    let (summary, _, tokens_before) = checkpoint.expect("compaction checkpoint");
    assert_eq!(summary, "## Goal\n- summarized goals");
    assert!(tokens_before > 80);
    let last_request = requests.lock().unwrap().last().cloned().unwrap();
    assert!(last_request.messages.iter().any(|message| matches!(
        message,
        Message::System { text } if text.contains("<compacted-summary>")
            && text.contains("summarized goals")
    )));
    assert!(
        last_request
            .messages
            .iter()
            .any(|message| matches!(message, Message::User { text } if text.contains("continue")))
    );
}
