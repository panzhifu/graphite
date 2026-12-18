use std::collections::VecDeque;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    cancel::CancellationToken,
    error::{AgentError, AgentResult},
    permission::{
        ApprovalResolver, PermissionDecision, PermissionMode, PermissionPolicy, ToolRisk,
    },
    session::{Session, SessionEvent, ToolCallId},
    streaming::{AgentStreamEvent, ModelStreamEvent},
    tool::{ToolContext, ToolRegistry, ToolSpec},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    System {
        text: String,
    },
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    ToolCall {
        id: ToolCallId,
        name: String,
        arguments: Value,
    },
    ToolResult {
        call_id: ToolCallId,
        name: String,
        output: String,
        ok: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: usize,
    pub output_tokens: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelAction {
    Text(String),
    ToolCall { name: String, arguments: Value },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelResponse {
    pub actions: Vec<ModelAction>,
    pub usage: Option<TokenUsage>,
}

impl ModelResponse {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            actions: vec![ModelAction::Text(text.into())],
            usage: None,
        }
    }

    pub fn tool_call(name: impl Into<String>, arguments: Value) -> Self {
        Self {
            actions: vec![ModelAction::ToolCall {
                name: name.into(),
                arguments,
            }],
            usage: None,
        }
    }
}

pub trait ModelAdapter: Send + Sync {
    fn name(&self) -> &str;

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse>;

    fn complete_stream(
        &self,
        request: &ModelRequest,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<ModelResponse> {
        let response = self.complete(request)?;
        on_event(ModelStreamEvent::Done(response.clone()))?;
        Ok(response)
    }

    /// Streaming call that observes a cancellation token.
    ///
    /// Adapters that can stop mid-stream override this. The default keeps the
    /// previous behaviour for adapters that cannot be interrupted.
    fn complete_stream_with_cancel(
        &self,
        request: &ModelRequest,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
        _cancellation: &CancellationToken,
    ) -> AgentResult<ModelResponse> {
        self.complete_stream(request, on_event)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    Completed,
    MaxSteps,
    Cancelled,
}

pub struct AgentLoop {
    model: Box<dyn ModelAdapter>,
    tools: ToolRegistry,
    max_steps: usize,
    system_prompt: String,
    permission: PermissionPolicy,
    approval: Option<Box<dyn ApprovalResolver>>,
}

impl AgentLoop {
    pub fn new(model: Box<dyn ModelAdapter>, tools: ToolRegistry, max_steps: usize) -> Self {
        Self {
            model,
            tools,
            max_steps: max_steps.max(1),
            system_prompt: "You are a helpful assistant.".into(),
            permission: PermissionPolicy::new(PermissionMode::Yolo),
            approval: None,
        }
    }

    pub fn with_permission(mut self, mode: PermissionMode) -> Self {
        self.permission = PermissionPolicy::new(mode);
        self
    }

    pub fn with_approval(mut self, approval: Box<dyn ApprovalResolver>) -> Self {
        self.approval = Some(approval);
        self
    }

    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = prompt.into();
        self
    }

    pub fn max_steps(&self) -> usize {
        self.max_steps
    }

    pub fn model_name(&self) -> &str {
        self.model.name()
    }

    pub fn tools(&self) -> &ToolRegistry {
        &self.tools
    }

    pub fn run_turn(
        &self,
        session: &mut Session,
        input: impl Into<String>,
        ctx: &mut ToolContext<'_>,
    ) -> AgentResult<TurnEndReason> {
        self.run_turn_stream_with_cancel(
            session,
            input,
            ctx,
            &mut |_| Ok(()),
            &CancellationToken::default(),
        )
    }

    pub fn run_turn_stream(
        &self,
        session: &mut Session,
        input: impl Into<String>,
        ctx: &mut ToolContext<'_>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason> {
        self.run_turn_stream_with_cancel(
            session,
            input,
            ctx,
            on_event,
            &CancellationToken::default(),
        )
    }

    pub fn run_turn_stream_with_cancel(
        &self,
        session: &mut Session,
        input: impl Into<String>,
        ctx: &mut ToolContext<'_>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<TurnEndReason> {
        if cancellation.is_cancelled() {
            return self.cancel_turn(session, on_event);
        }

        session.append(SessionEvent::User { text: input.into() });

        for _ in 0..self.max_steps {
            if cancellation.is_cancelled() {
                return self.cancel_turn(session, on_event);
            }

            let request = self.build_request(session);
            let response = match self.model.complete_stream_with_cancel(
                &request,
                &mut |event| {
                    match event {
                        ModelStreamEvent::TextDelta(delta) => {
                            on_event(AgentStreamEvent::TextDelta(delta))?;
                        }
                        ModelStreamEvent::ToolCallDelta(_) | ModelStreamEvent::Done(_) => {}
                    }
                    Ok(())
                },
                cancellation,
            ) {
                Ok(response) => response,
                Err(AgentError::Cancelled) => return self.cancel_turn(session, on_event),
                Err(error) => return Err(error),
            };

            if cancellation.is_cancelled() {
                return self.cancel_turn(session, on_event);
            }

            let used_tool = match self.apply_response_with_cancel(
                session,
                response,
                ctx,
                on_event,
                cancellation,
            ) {
                Ok(used) => used,
                Err(AgentError::Cancelled) => return self.cancel_turn(session, on_event),
                Err(error) => return Err(error),
            };

            if !used_tool {
                let reason = TurnEndReason::Completed;
                append_turn_end(session, &reason);
                on_event(AgentStreamEvent::TurnEnd(reason.clone()))?;
                return Ok(reason);
            }
        }

        let reason = TurnEndReason::MaxSteps;
        append_turn_end(session, &reason);
        on_event(AgentStreamEvent::TurnEnd(reason.clone()))?;
        Ok(reason)
    }

    fn cancel_turn(
        &self,
        session: &mut Session,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason> {
        let reason = TurnEndReason::Cancelled;
        append_turn_end(session, &reason);
        on_event(AgentStreamEvent::TurnEnd(reason))?;
        Err(AgentError::Cancelled)
    }

    fn apply_response_with_cancel(
        &self,
        session: &mut Session,
        response: ModelResponse,
        ctx: &mut ToolContext<'_>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<bool> {
        let mut used_tool = false;

        for action in response.actions {
            match action {
                ModelAction::Text(text) => {
                    session.append(SessionEvent::Assistant { text });
                }
                ModelAction::ToolCall { name, arguments } => {
                    used_tool = true;
                    on_event(AgentStreamEvent::ToolCall {
                        name: name.clone(),
                        arguments: arguments.clone(),
                    })?;

                    let call_id = ToolCallId::generate();
                    session.append(SessionEvent::ToolCall {
                        id: call_id.clone(),
                        name: name.clone(),
                        arguments: arguments.clone(),
                    });

                    let risk = self.tools.risk(&name).unwrap_or(ToolRisk::Unknown);
                    let allowed = match self.permission.decide(risk) {
                        PermissionDecision::Allow => true,
                        PermissionDecision::Deny => false,
                        PermissionDecision::Ask => self
                            .approval
                            .as_ref()
                            .map(|approval| approval.approve(&name, &arguments))
                            .transpose()?
                            .unwrap_or(false),
                    };

                    if !allowed {
                        session.append(SessionEvent::ToolResult {
                            call_id,
                            name,
                            output: "permission denied".into(),
                            ok: false,
                        });
                        continue;
                    }

                    if cancellation.is_cancelled() {
                        return Err(AgentError::Cancelled);
                    }

                    match self.tools.execute(&name, ctx, &arguments) {
                        Ok(output) => {
                            session.append(SessionEvent::ToolResult {
                                call_id,
                                name,
                                output,
                                ok: true,
                            });
                        }
                        Err(error) => {
                            session.append(SessionEvent::ToolResult {
                                call_id,
                                name,
                                output: error.to_string(),
                                ok: false,
                            });
                        }
                    }

                    if cancellation.is_cancelled() {
                        return Err(AgentError::Cancelled);
                    }
                }
            }
        }

        Ok(used_tool)
    }

    fn build_request(&self, session: &Session) -> ModelRequest {
        let mut messages = vec![Message::System {
            text: self.system_prompt.clone(),
        }];

        for event in session.events() {
            match event {
                SessionEvent::User { text } => messages.push(Message::User { text: text.clone() }),
                SessionEvent::Assistant { text } => {
                    messages.push(Message::Assistant { text: text.clone() })
                }
                SessionEvent::ToolResult {
                    call_id,
                    name,
                    output,
                    ok,
                } => messages.push(Message::ToolResult {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    output: output.clone(),
                    ok: *ok,
                }),
                SessionEvent::System { text } => {
                    messages.push(Message::System { text: text.clone() })
                }
                SessionEvent::ToolCall {
                    id,
                    name,
                    arguments,
                } => messages.push(Message::ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    arguments: arguments.clone(),
                }),
                SessionEvent::TurnEnd { .. } => {}
            }
        }

        ModelRequest {
            messages,
            tools: self.tools.specs(),
        }
    }
}

fn append_turn_end(session: &mut Session, reason: &TurnEndReason) {
    let text = match reason {
        TurnEndReason::Completed => "completed",
        TurnEndReason::MaxSteps => "max_steps",
        TurnEndReason::Cancelled => "cancelled",
    };
    session.append(SessionEvent::TurnEnd {
        reason: text.to_string(),
    });
}

pub struct MockModelAdapter {
    responses: Mutex<VecDeque<ModelResponse>>,
}

impl MockModelAdapter {
    pub fn new() -> Self {
        Self {
            responses: Mutex::new(VecDeque::new()),
        }
    }

    pub fn push_response(&self, response: ModelResponse) {
        self.responses.lock().unwrap().push_back(response);
    }
}

impl Default for MockModelAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelAdapter for MockModelAdapter {
    fn name(&self) -> &str {
        "mock"
    }

    fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| AgentError::InvalidEvent("no mock response queued".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::register_agent_principal;
    use crate::tool::{Tool, ToolContext, ToolSpec};
    use crate::{AGENT_SESSION_VERSION, SessionId};
    use pg_model::{ActorId, CommandEngine, Document, DocumentId};
    use serde_json::json;

    struct EchoTool;

    impl Tool for EchoTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "echo".into(),
                description: "Echo text".into(),
                parameters: json!({"type": "object"}),
                risk: ToolRisk::ReadOnly,
            }
        }

        fn execute(&self, _ctx: &mut ToolContext<'_>, arguments: &Value) -> AgentResult<String> {
            Ok(arguments
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string())
        }
    }

    fn test_engine() -> (CommandEngine, ActorId) {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        register_agent_principal(&mut document, actor);
        (CommandEngine::new(document), actor)
    }

    #[test]
    fn loop_executes_tool_then_finishes() {
        let model = MockModelAdapter::new();
        model.push_response(ModelResponse::tool_call("echo", json!({"text": "hi"})));
        model.push_response(ModelResponse::text("done"));

        let mut tools = ToolRegistry::new();
        tools.register(EchoTool);
        let loop_engine = AgentLoop::new(Box::new(model), tools, 4);

        let (mut engine, actor) = test_engine();
        let mut ctx = ToolContext::new(&mut engine, actor);
        let mut session = Session::new(SessionId::new("s1"));
        let reason = loop_engine
            .run_turn(&mut session, "say hi", &mut ctx)
            .unwrap();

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
        let loop_engine = AgentLoop::new(Box::new(model), ToolRegistry::new(), 4);
        let (mut engine, actor) = test_engine();
        let mut ctx = ToolContext::new(&mut engine, actor);
        let mut session = Session::new(SessionId::new("s1"));
        let token = CancellationToken::default();
        token.cancel();

        let error = loop_engine
            .run_turn_stream_with_cancel(&mut session, "hi", &mut ctx, &mut |_| Ok(()), &token)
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
        let loop_engine = AgentLoop::new(Box::new(model), ToolRegistry::new(), 4);
        let (mut engine, actor) = test_engine();
        let mut ctx = ToolContext::new(&mut engine, actor);
        let mut session = Session::new(SessionId::new("s1"));

        let error = loop_engine
            .run_turn_stream_with_cancel(&mut session, "hi", &mut ctx, &mut |_| Ok(()), &token)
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

        let mut tools = ToolRegistry::new();
        tools.register(EchoTool);
        let loop_engine = AgentLoop::new(Box::new(model), tools, 2);

        let (mut engine, actor) = test_engine();
        let mut ctx = ToolContext::new(&mut engine, actor);
        let mut session = Session::new(SessionId::new("s1"));
        let reason = loop_engine
            .run_turn(&mut session, "loop", &mut ctx)
            .unwrap();

        assert_eq!(reason, TurnEndReason::MaxSteps);
        assert_eq!(session.header.version, AGENT_SESSION_VERSION);
    }
}
