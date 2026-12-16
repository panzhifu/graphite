use std::collections::VecDeque;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    Completed,
    MaxSteps,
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
        self.run_turn_with_events(session, input, ctx, None)
    }

    pub fn run_turn_stream(
        &self,
        session: &mut Session,
        input: impl Into<String>,
        ctx: &mut ToolContext<'_>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason> {
        self.run_turn_with_events(session, input, ctx, Some(on_event))
    }

    fn run_turn_with_events(
        &self,
        session: &mut Session,
        input: impl Into<String>,
        ctx: &mut ToolContext<'_>,
        mut on_event: Option<&mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>>,
    ) -> AgentResult<TurnEndReason> {
        session.append(SessionEvent::User { text: input.into() });

        for _ in 0..self.max_steps {
            let request = self.build_request(session);
            let response = if let Some(callback) = on_event.as_mut() {
                self.model.complete_stream(&request, &mut |event| {
                    match event {
                        ModelStreamEvent::TextDelta(delta) => {
                            callback(AgentStreamEvent::TextDelta(delta))?;
                        }
                        ModelStreamEvent::ToolCallDelta(_) | ModelStreamEvent::Done(_) => {}
                    }
                    Ok(())
                })?
            } else {
                self.model.complete(&request)?
            };

            let used_tool = self.apply_response(session, response, ctx, &mut on_event)?;
            if !used_tool {
                let reason = TurnEndReason::Completed;
                append_turn_end(session, &reason);
                if let Some(callback) = on_event.as_mut() {
                    callback(AgentStreamEvent::TurnEnd(reason.clone()))?;
                }
                return Ok(reason);
            }
        }

        let reason = TurnEndReason::MaxSteps;
        append_turn_end(session, &reason);
        if let Some(callback) = on_event.as_mut() {
            callback(AgentStreamEvent::TurnEnd(reason.clone()))?;
        }
        Ok(reason)
    }

    fn apply_response(
        &self,
        session: &mut Session,
        response: ModelResponse,
        ctx: &mut ToolContext<'_>,
        on_event: &mut Option<&mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>>,
    ) -> AgentResult<bool> {
        let mut used_tool = false;

        for action in response.actions {
            match action {
                ModelAction::Text(text) => {
                    session.append(SessionEvent::Assistant { text });
                }
                ModelAction::ToolCall { name, arguments } => {
                    used_tool = true;
                    if let Some(callback) = on_event.as_mut() {
                        callback(AgentStreamEvent::ToolCall {
                            name: name.clone(),
                            arguments: arguments.clone(),
                        })?;
                    }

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
