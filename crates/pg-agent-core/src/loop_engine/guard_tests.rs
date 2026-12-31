use super::*;
use crate::{SessionId, ToolDispatcher, ToolRisk};
use serde_json::json;

struct EchoDispatcher;

impl ToolDispatcher for EchoDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "echo".into(),
            description: "Echo".into(),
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

struct ErrorAdapter;

impl ModelAdapter for ErrorAdapter {
    fn name(&self) -> &str {
        "error"
    }

    fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
        Err(AgentError::Http("upstream failed".into()))
    }
}

#[test]
fn non_cancel_error_writes_turn_end_and_emits_turn_end_event() {
    let engine = AgentLoop::new(Box::new(ErrorAdapter), EchoDispatcher);
    let mut session = Session::new(SessionId::new("error-turn"));
    let mut events = Vec::new();
    let result = engine.run_turn_stream(&mut session, "hi", &mut |event| {
        events.push(event);
        Ok(())
    });
    assert!(result.is_err());
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::TurnEnd { reason } if reason == "error"
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentStreamEvent::TurnEnd(TurnEndReason::Error)))
    );
}

#[test]
fn truncated_tool_call_is_recorded_but_not_executed() {
    let model = MockModelAdapter::new();
    let mut truncated =
        ModelResponse::tool_call("echo", json!({"__truncated_arguments": "{\"text\":\"par"}));
    truncated.stop_reason = StopReason::Length;
    model.push_response(truncated);
    model.push_response(ModelResponse::text("recovered"));
    let engine = AgentLoop::new(Box::new(model), EchoDispatcher).with_step_limit(Some(4));
    let mut session = Session::new(SessionId::new("truncated"));
    let reason = engine.run_turn(&mut session, "go").unwrap();
    assert_eq!(reason, TurnEndReason::Completed);
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::ToolResult { output, ok: false, .. } if output.contains("TOOL_CALL_TRUNCATED")
    )));
    assert!(
        !session
            .events()
            .any(|event| matches!(event, SessionEvent::ToolResult { ok: true, .. }))
    );
}

#[test]
fn repeated_identical_calls_remind_without_hard_stop() {
    let model = MockModelAdapter::new();
    for _ in 0..8 {
        model.push_response(ModelResponse::tool_call("echo", json!({"text": "again"})));
    }
    model.push_response(ModelResponse::text("done"));
    let engine = AgentLoop::new(Box::new(model), EchoDispatcher);
    let mut session = Session::new(SessionId::new("reminders"));
    let reason = engine.run_turn(&mut session, "loop").unwrap();
    assert_eq!(reason, TurnEndReason::Completed);
    let reminders: Vec<&str> = session
        .events()
        .filter_map(|event| match event {
            SessionEvent::System { text } if text.contains("重复调用") => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reminders.len(), 3);
    assert!(reminders[0].contains("相同参数"));
    assert!(reminders[1].contains("consecutive_calls: 5"));
    assert!(reminders[2].contains("consecutive_calls: 8"));
}

struct LoadedDispatcher;

impl ToolDispatcher for LoadedDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "search".into(),
                description: "Search".into(),
                parameters: json!({"type": "object"}),
                risk: ToolRisk::ReadOnly,
                ..Default::default()
            },
            ToolSpec {
                name: "echo".into(),
                description: "Echo".into(),
                parameters: json!({"type": "object"}),
                risk: ToolRisk::ReadOnly,
                ..Default::default()
            },
        ]
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        matches!(name, "search" | "echo").then_some(ToolRisk::ReadOnly)
    }

    fn execute(&self, name: &str, _: &Value) -> AgentResult<String> {
        match name {
            "search" => Ok("{\"loaded\":[\"echo\"]}".into()),
            "echo" => Ok("ok".into()),
            _ => Err(AgentError::UnknownTool(name.into())),
        }
    }

    fn drain_loaded_tools(&self) -> Vec<String> {
        vec!["echo".into()]
    }
}

#[test]
fn tool_search_loadout_is_written_to_session_events() {
    let model = MockModelAdapter::new();
    model.push_response(ModelResponse::tool_call("search", json!({"query": "echo"})));
    model.push_response(ModelResponse::text("done"));
    let engine = AgentLoop::new(Box::new(model), LoadedDispatcher);
    let mut session = Session::new(SessionId::new("loaded"));
    engine.run_turn(&mut session, "find").unwrap();
    assert_eq!(session.loaded_tools(), vec!["echo".to_owned()]);
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::ToolsLoaded { tools } if tools == &vec!["echo".to_owned()]
    )));
}

#[test]
fn lifecycle_hooks_fire_before_and_after_completed_and_error_turns() {
    use pg_hooks::{HookDispatcher, HookExecutor, HookInput, HookOutput, HookRuntime, HookSpec};

    struct RecordingExecutor(Arc<std::sync::Mutex<Vec<String>>>);
    impl HookExecutor for RecordingExecutor {
        fn run(&self, spec: &HookSpec, input: &HookInput) -> Result<HookOutput, String> {
            self.0
                .lock()
                .unwrap()
                .push(format!("{}:{:?}", spec.name, input.event));
            Ok(HookOutput::allow())
        }
    }

    fn runtime(events: Arc<std::sync::Mutex<Vec<String>>>) -> HookRuntime {
        HookRuntime::new(
            HookDispatcher::new(vec![
                HookSpec::new(
                    "start",
                    pg_hooks::HookEvent::SessionStart,
                    None,
                    "start",
                    pg_hooks::HookSource::User,
                ),
                HookSpec::new(
                    "before",
                    pg_hooks::HookEvent::BeforeTurn,
                    None,
                    "before",
                    pg_hooks::HookSource::User,
                ),
                HookSpec::new(
                    "after",
                    pg_hooks::HookEvent::AfterTurn,
                    None,
                    "after",
                    pg_hooks::HookSource::User,
                ),
            ]),
            Arc::new(RecordingExecutor(events)),
            true,
        )
    }

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let model = MockModelAdapter::new();
    model.push_response(ModelResponse::text("done"));
    let engine =
        AgentLoop::new(Box::new(model), EchoDispatcher).with_hooks(runtime(events.clone()));
    let mut session = Session::new(SessionId::new("hook-turn"));
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::Completed
    );
    assert_eq!(
        &*events.lock().unwrap(),
        &[
            "start:SessionStart".to_owned(),
            "before:BeforeTurn".to_owned(),
            "after:AfterTurn".to_owned()
        ]
    );

    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let engine =
        AgentLoop::new(Box::new(ErrorAdapter), EchoDispatcher).with_hooks(runtime(events.clone()));
    let mut session = Session::new(SessionId::new("hook-error"));
    assert!(engine.run_turn(&mut session, "go").is_err());
    assert_eq!(
        &*events.lock().unwrap(),
        &[
            "start:SessionStart".to_owned(),
            "before:BeforeTurn".to_owned(),
            "after:AfterTurn".to_owned()
        ]
    );
}

struct OverflowAdapter;

impl ModelAdapter for OverflowAdapter {
    fn name(&self) -> &str {
        "overflow"
    }

    fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
        Err(AgentError::Http(
            "context_length_exceeded: maximum context length reached".into(),
        ))
    }
}

#[test]
fn persistent_context_overflow_is_classified_in_turn_end() {
    let engine = AgentLoop::new(Box::new(OverflowAdapter), EchoDispatcher);
    let mut session = Session::new(SessionId::new("overflow-turn"));
    let reason = engine.run_turn(&mut session, "go").unwrap();
    assert_eq!(reason, TurnEndReason::ContextOverflow);
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::TurnEnd { reason } if reason == "context_overflow"
    )));
}

struct TwoPassAdapter {
    summary_calls: Arc<std::sync::Mutex<Vec<String>>>,
}

impl ModelAdapter for TwoPassAdapter {
    fn name(&self) -> &str {
        "two-pass"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        if request.tools.is_empty() {
            let prompt = request
                .messages
                .iter()
                .filter_map(|message| match message {
                    Message::User { text } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut calls = self.summary_calls.lock().unwrap();
            let number = calls.len() + 1;
            calls.push(prompt);
            return Ok(ModelResponse::text(format!("pass-{number}")));
        }
        Ok(ModelResponse::text("final"))
    }
}

#[test]
fn two_pass_compaction_runs_prefix_then_tail_summary() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let adapter = TwoPassAdapter {
        summary_calls: calls.clone(),
    };
    let engine = AgentLoop::new(Box::new(adapter), EchoDispatcher)
        .with_context_spec(crate::ContextSpec {
            auto: true,
            context_window: 1_000,
            max_output_tokens: Some(100),
            effective_window: 1_000,
            reserve_tokens: 100,
            threshold_tokens: 80,
            retain_tokens: 20,
        })
        .with_two_pass_compaction(true);
    let mut session = Session::new(SessionId::new("two-pass"));
    for index in 0..12 {
        session.append(SessionEvent::User {
            text: format!("history-{index} {}", "x".repeat(300)),
        });
        session.append(SessionEvent::Assistant {
            text: format!("answer-{index} {}", "y".repeat(300)),
        });
    }
    assert_eq!(
        engine.run_turn(&mut session, "now").unwrap(),
        TurnEndReason::Completed
    );
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].contains("history-"));
    assert!(calls[1].contains("pass-1"));
    let summary = session.events().find_map(|event| match event {
        SessionEvent::Compaction { summary, .. } => Some(summary.clone()),
        _ => None,
    });
    assert_eq!(summary.as_deref(), Some("pass-2"));
}

#[test]
fn second_compaction_merges_previous_summary() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let adapter = TwoPassAdapter {
        summary_calls: calls.clone(),
    };
    let engine =
        AgentLoop::new(Box::new(adapter), EchoDispatcher).with_context_spec(crate::ContextSpec {
            auto: true,
            context_window: 1_000,
            max_output_tokens: Some(100),
            effective_window: 1_000,
            reserve_tokens: 100,
            threshold_tokens: 80,
            retain_tokens: 20,
        });
    let mut session = Session::new(SessionId::new("merge-summary"));
    for index in 0..12 {
        session.append(SessionEvent::User {
            text: format!("history-{index} {}", "x".repeat(300)),
        });
        session.append(SessionEvent::Assistant {
            text: format!("answer-{index} {}", "y".repeat(300)),
        });
    }
    assert_eq!(
        engine.run_turn(&mut session, "first").unwrap(),
        TurnEndReason::Completed
    );
    for index in 12..24 {
        session.append(SessionEvent::User {
            text: format!("history-{index} {}", "x".repeat(300)),
        });
        session.append(SessionEvent::Assistant {
            text: format!("answer-{index} {}", "y".repeat(300)),
        });
    }
    assert_eq!(
        engine.run_turn(&mut session, "second").unwrap(),
        TurnEndReason::Completed
    );
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].contains("# Previous checkpoint summary"));
    assert!(calls[1].contains("pass-1"));
    let summaries: Vec<_> = session
        .events()
        .filter_map(|event| match event {
            SessionEvent::Compaction { summary, .. } => Some(summary.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(summaries.last().map(String::as_str), Some("pass-2"));
}

struct ProgressDispatcher;

impl ToolDispatcher for ProgressDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "progress".into(),
            description: "Progress".into(),
            parameters: json!({"type": "object"}),
            risk: ToolRisk::ReadOnly,
            ..Default::default()
        }]
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        (name == "progress").then_some(ToolRisk::ReadOnly)
    }

    fn execute(&self, _name: &str, _: &Value) -> AgentResult<String> {
        Ok("done".into())
    }

    fn execute_with(&self, call: &crate::ToolInvocation<'_>) -> AgentResult<String> {
        if let Some(progress) = call.progress {
            progress(pg_tool_api::ToolProgress::text("halfway"));
        }
        Ok("done".into())
    }
}

#[test]
fn tool_progress_events_are_forwarded_to_the_stream() {
    let model = MockModelAdapter::new();
    model.push_response(ModelResponse::tool_call("progress", json!({})));
    model.push_response(ModelResponse::text("finished"));
    let engine = AgentLoop::new(Box::new(model), ProgressDispatcher);
    let mut session = Session::new(SessionId::new("progress"));
    let mut progress = Vec::new();
    engine
        .run_turn_stream(&mut session, "go", &mut |event| {
            if let AgentStreamEvent::ToolProgress {
                name,
                progress: update,
            } = event
            {
                progress.push((name, update.render_text()));
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        progress,
        vec![("progress".to_owned(), "halfway".to_owned())]
    );
}
