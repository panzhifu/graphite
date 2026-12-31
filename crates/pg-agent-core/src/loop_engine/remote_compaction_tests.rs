use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::{
    AgentError, AgentResult, ContextSpec, Session, SessionId, ToolDispatcher, ToolRisk, ToolSpec,
};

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

struct RemoteAdapter {
    fail_remote: bool,
    remote_calls: Mutex<usize>,
    complete_requests: Mutex<Vec<ModelRequest>>,
    remote_requests: Mutex<Vec<ModelRequest>>,
}

impl RemoteAdapter {
    fn new(fail_remote: bool) -> Self {
        Self {
            fail_remote,
            remote_calls: Mutex::new(0),
            complete_requests: Mutex::new(Vec::new()),
            remote_requests: Mutex::new(Vec::new()),
        }
    }
}

impl ModelAdapter for RemoteAdapter {
    fn name(&self) -> &str {
        "remote-compaction-test"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.complete_requests.lock().unwrap().push(request.clone());
        if request.tools.is_empty() {
            Ok(ModelResponse::text("local fallback summary"))
        } else {
            Ok(ModelResponse::text("final answer"))
        }
    }

    fn supports_remote_compaction(&self) -> bool {
        true
    }

    fn remote_compact(&self, request: &ModelRequest) -> AgentResult<RemoteCompactionResponse> {
        *self.remote_calls.lock().unwrap() += 1;
        self.remote_requests.lock().unwrap().push(request.clone());
        if self.fail_remote {
            return Err(AgentError::InvalidEvent(
                "backend rejected remote compaction".into(),
            ));
        }
        Ok(RemoteCompactionResponse {
            compaction: RemoteCompaction {
                kind: RemoteCompactionKind::Compaction,
                id: Some("cmp_1".into()),
                encrypted_content: "opaque-checkpoint".into(),
            },
            usage: Some(TokenUsage {
                input_tokens: 42,
                output_tokens: 7,
                ..Default::default()
            }),
        })
    }
}

fn loaded_session(id: &str) -> Session {
    let mut session = Session::new(SessionId::new(id));
    for index in 0..12 {
        session.append(SessionEvent::User {
            text: format!("history-{index} {}", "x".repeat(300)),
        });
        session.append(SessionEvent::Assistant {
            text: format!("answer-{index} {}", "y".repeat(300)),
        });
    }
    session
}

fn spec() -> ContextSpec {
    ContextSpec {
        auto: true,
        context_window: 1_000,
        max_output_tokens: Some(100),
        effective_window: 1_000,
        reserve_tokens: 100,
        threshold_tokens: 80,
        retain_tokens: 20,
    }
}

#[test]
fn remote_compaction_stores_opaque_checkpoint_and_replays_it() {
    let adapter = Arc::new(RemoteAdapter::new(false));
    struct SharedAdapter(Arc<RemoteAdapter>);
    impl ModelAdapter for SharedAdapter {
        fn name(&self) -> &str {
            self.0.name()
        }
        fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
            self.0.complete(request)
        }
        fn supports_remote_compaction(&self) -> bool {
            self.0.supports_remote_compaction()
        }
        fn remote_compact(&self, request: &ModelRequest) -> AgentResult<RemoteCompactionResponse> {
            self.0.remote_compact(request)
        }
    }

    let engine = AgentLoop::new(Box::new(SharedAdapter(adapter.clone())), EchoDispatcher)
        .with_context_spec(spec());
    let mut session = loaded_session("remote-ok");
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::Completed
    );

    assert_eq!(*adapter.remote_calls.lock().unwrap(), 1);
    let checkpoint = session.events().find_map(|event| match event {
        SessionEvent::Compaction {
            summary,
            first_kept_seq,
            remote,
            ..
        } => Some((summary.clone(), *first_kept_seq, remote.clone())),
        _ => None,
    });
    let (summary, first_kept_seq, remote) = checkpoint.expect("remote compaction event");
    assert!(summary.contains("Earlier conversation checkpoint"));
    assert!(first_kept_seq > 0);
    assert_eq!(
        remote,
        Some(RemoteCompaction {
            kind: RemoteCompactionKind::Compaction,
            id: Some("cmp_1".into()),
            encrypted_content: "opaque-checkpoint".into(),
        })
    );

    // The next model request replays the opaque checkpoint and only the
    // retained tail after `first_kept_seq`.
    let requests = adapter.complete_requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let messages = &requests[0].messages;
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::RemoteCompaction { id, encrypted_content, .. }
            if id.as_deref() == Some("cmp_1") && encrypted_content == "opaque-checkpoint"
    )));
    assert!(!messages.iter().any(|message| matches!(
        message,
        Message::User { text } if text.contains("<compacted-summary>")
    )));
    assert!(!messages.iter().any(|message| matches!(
        message,
        Message::User { text } if text == &format!("history-0 {}", "x".repeat(300))
    )));
}

#[test]
fn remote_compaction_failure_falls_back_to_local_summary() {
    let adapter = Arc::new(RemoteAdapter::new(true));
    struct SharedAdapter(Arc<RemoteAdapter>);
    impl ModelAdapter for SharedAdapter {
        fn name(&self) -> &str {
            self.0.name()
        }
        fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
            self.0.complete(request)
        }
        fn supports_remote_compaction(&self) -> bool {
            self.0.supports_remote_compaction()
        }
        fn remote_compact(&self, request: &ModelRequest) -> AgentResult<RemoteCompactionResponse> {
            self.0.remote_compact(request)
        }
    }

    let engine = AgentLoop::new(Box::new(SharedAdapter(adapter.clone())), EchoDispatcher)
        .with_context_spec(spec());
    let mut session = loaded_session("remote-fallback");
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::Completed
    );
    assert_eq!(*adapter.remote_calls.lock().unwrap(), 1);
    let checkpoint = session.events().find_map(|event| match event {
        SessionEvent::Compaction {
            summary, remote, ..
        } => Some((summary.clone(), remote.clone())),
        _ => None,
    });
    assert_eq!(checkpoint, Some(("local fallback summary".into(), None)));
    let requests = adapter.complete_requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].tools.is_empty());
    assert!(requests[1].messages.iter().any(|message| matches!(
        message,
        Message::User { text }
            if text.contains("<compacted-summary>")
                && text.contains("local fallback summary")
    )));
}
