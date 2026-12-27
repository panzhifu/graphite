use super::*;
use crate::{AGENT_SESSION_VERSION, SessionId, ToolRisk};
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

    let loop_engine = AgentLoop::new(Box::new(model), EchoDispatcher, 4);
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
    let loop_engine = AgentLoop::new(Box::new(adapter), EmptyDispatcher, 1);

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
    let loop_engine = AgentLoop::new(Box::new(model), EmptyDispatcher, 4);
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
    let loop_engine = AgentLoop::new(Box::new(model), EmptyDispatcher, 4);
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

#[test]
fn loop_stops_at_max_steps() {
    let model = MockModelAdapter::new();
    for _ in 0..3 {
        model.push_response(ModelResponse::tool_call("echo", json!({"text": "again"})));
    }

    let loop_engine = AgentLoop::new(Box::new(model), EchoDispatcher, 2);
    let mut session = Session::new(SessionId::new("s1"));
    let reason = loop_engine.run_turn(&mut session, "loop").unwrap();

    assert_eq!(reason, TurnEndReason::MaxSteps);
    assert_eq!(session.header.version, AGENT_SESSION_VERSION);
}
