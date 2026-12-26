use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ApprovalRequest,
    cancel::CancellationToken,
    collaboration::{Collaboration, Member, Supervisor},
    context::{ContextBudget, compress_session},
    error::{AgentError, AgentResult},
    permission::{ApprovalResolver, PermissionDecision, PermissionMode, PermissionPolicy},
    session::{Session, SessionEvent, ToolCallId},
    streaming::{AgentStreamEvent, ModelStreamEvent},
    tool::{NoTools, ToolDispatcher, ToolInvocation, ToolSpec},
    vision::ModelImage,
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
    UserWithImages {
        text: String,
        images: Vec<ModelImage>,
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

#[derive(Clone)]
pub struct AgentLoop {
    model: Arc<dyn ModelAdapter>,
    tools: Arc<dyn ToolDispatcher>,
    max_steps: usize,
    system_prompt: String,
    permission: PermissionPolicy,
    approval: Option<Arc<dyn ApprovalResolver>>,
    collaboration: Option<Collaboration>,
    member: Option<Member>,
    approval_timeout: Duration,
    context_budget: ContextBudget,
    knowledge: Option<crate::Knowledge>,
    turn_images: Vec<ModelImage>,
}

impl AgentLoop {
    pub fn new<D: ToolDispatcher + 'static>(
        model: Box<dyn ModelAdapter>,
        tools: D,
        max_steps: usize,
    ) -> Self {
        Self::from_shared(Arc::from(model), tools, max_steps)
    }

    pub fn from_shared(
        model: Arc<dyn ModelAdapter>,
        tools: impl ToolDispatcher + 'static,
        max_steps: usize,
    ) -> Self {
        Self {
            model,
            tools: Arc::new(tools),
            member: None,
            collaboration: None,
            approval_timeout: Duration::from_secs(300),
            max_steps: max_steps.max(1),
            system_prompt: "You are a helpful assistant.".into(),
            permission: PermissionPolicy::new(PermissionMode::Yolo),
            approval: None,
            context_budget: ContextBudget::default(),
            knowledge: None,
            turn_images: Vec::new(),
        }
    }

    pub fn without_tools(model: Box<dyn ModelAdapter>, max_steps: usize) -> Self {
        Self::new(model, NoTools, max_steps)
    }

    pub fn with_approval_timeout(mut self, timeout: Duration) -> Self {
        self.approval_timeout = timeout;
        self
    }

    pub fn with_collaboration(mut self, collaboration: Collaboration) -> Self {
        self.collaboration = Some(collaboration);
        self
    }

    pub fn with_permission(mut self, mode: PermissionMode) -> Self {
        self.permission = PermissionPolicy::new(mode);
        self
    }

    pub fn with_approval(mut self, approval: Box<dyn ApprovalResolver>) -> Self {
        self.approval = Some(Arc::from(approval));
        self
    }

    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = prompt.into();
        self
    }

    pub fn with_knowledge(mut self, knowledge: crate::Knowledge) -> Self {
        self.knowledge = Some(knowledge);
        self
    }

    /// Attach images to the latest user message for this turn. Images stay
    /// ephemeral request context and are not written into the session log.
    pub fn with_turn_images(mut self, images: Vec<ModelImage>) -> Self {
        self.turn_images = images;
        self
    }

    pub fn with_context_budget(mut self, budget: ContextBudget) -> Self {
        self.context_budget = budget.normalized();
        self
    }

    pub fn max_steps(&self) -> usize {
        self.max_steps
    }

    pub fn model_name(&self) -> &str {
        self.model.name()
    }

    pub fn tools(&self) -> &dyn ToolDispatcher {
        self.tools.as_ref()
    }

    pub(crate) fn shared_tools(&self) -> Arc<dyn ToolDispatcher> {
        self.tools.clone()
    }

    pub fn run_turn(
        &self,
        session: &mut Session,
        input: impl Into<String>,
    ) -> AgentResult<TurnEndReason> {
        self.run_turn_stream_with_cancel(
            session,
            input,
            &mut |_| Ok(()),
            &CancellationToken::default(),
        )
    }

    pub fn run_turn_stream(
        &self,
        session: &mut Session,
        input: impl Into<String>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason> {
        self.run_turn_stream_with_cancel(session, input, on_event, &CancellationToken::default())
    }

    pub fn run_turn_stream_with_cancel(
        &self,
        session: &mut Session,
        input: impl Into<String>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<TurnEndReason> {
        if cancellation.is_cancelled() {
            return Self::finish_turn(session, Err(AgentError::Cancelled), on_event);
        }

        let input = Some(input.into());
        let Some(config) = &self.collaboration else {
            if session.collaboration.is_some() {
                return Err(AgentError::InvalidEvent(
                    "collaboration scope required".into(),
                ));
            }
            let result = self.run_steps(session, input, on_event, cancellation);
            return Self::finish_turn(session, result, on_event);
        };
        if self
            .knowledge
            .as_ref()
            .is_some_and(|k| k.scope() != config.scope())
        {
            return Err(AgentError::InvalidArguments(
                "knowledge scope mismatch".into(),
            ));
        }
        let mut child = self.clone();
        child.collaboration = None;
        child.max_steps = self.max_steps.min(32);
        let supervisor = Supervisor::start(session, config.clone(), child, cancellation)?;
        let result =
            self.clone()
                .bind(supervisor.lead())
                .run_steps(session, input, on_event, cancellation);
        supervisor.finish(session, &result);
        Self::finish_turn(session, result, on_event)
    }

    fn bind(mut self, member: Member) -> Self {
        member.describe(&mut self.system_prompt);
        self.member = Some(member);
        self.collaboration = None;
        self
    }

    pub(crate) fn run_child(
        mut self,
        member: Member,
        tools: impl ToolDispatcher + 'static,
        session: &mut Session,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<TurnEndReason> {
        self.tools = Arc::new(tools);
        let result = self
            .bind(member)
            .run_steps(session, None, on_event, cancellation);
        Self::finish_turn(session, result, on_event)
    }

    fn run_steps(
        &self,
        session: &mut Session,
        input: Option<String>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<TurnEndReason> {
        if let Some(text) = input {
            session.append(SessionEvent::User { text });
        }
        for step in 0..self.max_steps {
            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }

            if let Some(member) = &self.member {
                member.admit(session);
            }
            let request = self.build_request(session)?;
            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            let response = self.model.complete_stream_with_cancel(
                &request,
                &mut |event| {
                    match event {
                        ModelStreamEvent::TextDelta(delta) => {
                            on_event(AgentStreamEvent::TextDelta(delta))?;
                        }
                        ModelStreamEvent::ReasoningDelta(delta) => {
                            on_event(AgentStreamEvent::ReasoningDelta(delta))?;
                        }
                        ModelStreamEvent::ToolCallDelta(_) | ModelStreamEvent::Done(_) => {}
                    }
                    Ok(())
                },
                cancellation,
            )?;

            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }

            let used_tool = self.apply_response_with_cancel(
                session,
                response,
                &request.tools,
                on_event,
                cancellation,
            )?;
            if used_tool {
                continue;
            }
            if let Some(member) = &self.member
                && !member.settled(step + 1 < self.max_steps)?
            {
                continue;
            }
            return Ok(TurnEndReason::Completed);
        }
        Ok(TurnEndReason::MaxSteps)
    }

    // The lead's end marker follows supervision, including any input that
    // arrived during cancellation or while the last step exhausted its budget.
    fn finish_turn(
        session: &mut Session,
        result: AgentResult<TurnEndReason>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason> {
        let reason = match &result {
            Ok(reason) => reason.clone(),
            Err(AgentError::Cancelled) => TurnEndReason::Cancelled,
            Err(_) => return result,
        };
        append_turn_end(session, &reason);
        on_event(AgentStreamEvent::TurnEnd(reason))?;
        result
    }

    fn apply_response_with_cancel(
        &self,
        session: &mut Session,
        response: ModelResponse,
        offered: &[ToolSpec],
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<bool> {
        let mut used_tool = false;

        if self.member.is_some() && response.actions.len() > 32 {
            return Err(AgentError::InvalidEvent(
                "too many actions in one collaboration step".into(),
            ));
        }
        for action in response.actions {
            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            match action {
                ModelAction::Text(text) => {
                    session.append(SessionEvent::Assistant { text });
                }
                ModelAction::ToolCall { name, arguments } => {
                    used_tool = true;
                    if self.member.is_some() && name.trim().is_empty() {
                        return Err(AgentError::InvalidArguments("empty tool name".into()));
                    }
                    on_event(AgentStreamEvent::ToolCall {
                        name: name.clone(),
                        arguments: arguments.clone(),
                    })?;

                    let call_id = ToolCallId::generate();
                    let call = ToolInvocation {
                        name: &name,
                        arguments: &arguments,
                        session_id: session.id(),
                        call_id: &call_id,
                        cancellation,
                        member: self.member.as_ref(),
                        agent: self.member.as_ref().map(Member::path),
                    };
                    let spec = offered.iter().find(|spec| spec.name == name);
                    let allowed = match spec {
                        Some(spec) => self.authorize(&call, spec)?,
                        None => false,
                    };
                    if cancellation.is_cancelled() {
                        return Err(AgentError::Cancelled);
                    }
                    let (output, ok) = if allowed {
                        match self.tools.execute_with(&call) {
                            Ok(output) => (output, true),
                            Err(AgentError::UnknownTool(_)) => ("permission denied".into(), false),
                            Err(error) => (error.to_string(), false),
                        }
                    } else {
                        ("permission denied".into(), false)
                    };
                    session.append(SessionEvent::ToolCall {
                        id: call_id.clone(),
                        name: name.clone(),
                        arguments,
                    });
                    on_event(AgentStreamEvent::ToolResult {
                        name: name.clone(),
                        ok,
                        output: output.clone(),
                    })?;
                    session.append(SessionEvent::ToolResult {
                        call_id,
                        name,
                        output,
                        ok,
                    });
                    if cancellation.is_cancelled() {
                        return Err(AgentError::Cancelled);
                    }
                }
            }
        }

        Ok(used_tool)
    }

    fn authorize(&self, call: &ToolInvocation<'_>, spec: &ToolSpec) -> AgentResult<bool> {
        let current = || {
            self.tools.risk(call.name) == Some(spec.risk)
                && self.tools.specs().contains(spec)
                && self.tools.allows(call.name, call.arguments)
        };
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        if !current() {
            return Ok(false);
        }
        match self.permission.decide(spec.risk) {
            PermissionDecision::Allow => Ok(true),
            PermissionDecision::Deny => Ok(false),
            PermissionDecision::Ask => {
                let Some(approval) = &self.approval else {
                    return Ok(false);
                };
                let Some(expires_at) = Instant::now().checked_add(self.approval_timeout) else {
                    return Ok(false);
                };
                let granted = match call.agent {
                    Some(agent) => approval.approve_request(&ApprovalRequest {
                        agent,
                        session_id: call.session_id,
                        call_id: call.call_id,
                        tool: call.name,
                        arguments: call.arguments,
                        cancellation: call.cancellation,
                        expires_at,
                    })?,
                    None => approval.approve(call.name, call.arguments)?,
                };
                Ok(granted
                    && !call.cancellation.is_cancelled()
                    && current()
                    && Instant::now() < expires_at)
            }
        }
    }

    fn build_request(&self, session: &Session) -> AgentResult<ModelRequest> {
        let tools: Vec<_> = self
            .tools
            .specs()
            .into_iter()
            .filter(|spec| {
                self.permission.decide(spec.risk) != PermissionDecision::Deny
                    && self.tools.risk(&spec.name) == Some(spec.risk)
            })
            .collect();
        let mut messages = compress_session(session, self.context_budget, &self.system_prompt);
        if let Some(knowledge) = &self.knowledge {
            let ancestors = match &self.member {
                Some(member) => member.ancestors(),
                None => session.header.parent_session.iter().cloned().collect(),
            };
            let query = messages
                .iter()
                .rev()
                .find_map(|message| match message {
                    Message::User { text } | Message::UserWithImages { text, .. } => {
                        Some(text.as_str())
                    }
                    _ => None,
                })
                .unwrap_or_default();
            if ancestors.len() == session.header.delegation_depth as usize
                && let Some(text) = knowledge.context(
                    session.id(),
                    &ancestors,
                    &tools,
                    self.context_budget.max_chars / 2,
                    query,
                )?
            {
                messages.insert(1, Message::User { text });
            }
        }
        if !self.turn_images.is_empty()
            && let Some(index) = messages
                .iter()
                .rposition(|message| matches!(message, Message::User { .. }))
            && let Message::User { text } = &messages[index]
        {
            let text = text.clone();
            messages[index] = Message::UserWithImages {
                text,
                images: self.turn_images.clone(),
            };
        }
        Ok(ModelRequest { messages, tools })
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
}
