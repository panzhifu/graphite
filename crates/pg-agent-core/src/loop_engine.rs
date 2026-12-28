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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerMessageInput {
    pub message_id: u64,
    pub sender_employee_id: String,
    pub sender_name: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Total prompt-side input tokens, including cached tokens.
    pub input_tokens: usize,
    pub output_tokens: usize,
    /// Prompt tokens served from provider cache (subset of `input_tokens`).
    #[serde(default)]
    pub cache_read_tokens: usize,
    /// Prompt tokens written to provider cache.
    #[serde(default)]
    pub cache_write_tokens: usize,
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
    /// Optional explicit safety cap for embedded harnesses such as
    /// collaboration members. `None` (the default) mirrors dsh: a turn keeps
    /// running until the model stops calling tools, cancellation, or an error.
    step_limit: Option<usize>,
    system_prompt: String,
    permission: PermissionPolicy,
    approval: Option<Arc<dyn ApprovalResolver>>,
    collaboration: Option<Collaboration>,
    member: Option<Member>,
    approval_timeout: Duration,
    context_budget: ContextBudget,
    knowledge: Option<crate::Knowledge>,
    turn_images: Vec<ModelImage>,
    input_images: Vec<ModelImage>,
    context_window: usize,
    model_label: Option<String>,
}

impl AgentLoop {
    pub fn new<D: ToolDispatcher + 'static>(model: Box<dyn ModelAdapter>, tools: D) -> Self {
        Self::from_shared(Arc::from(model), tools)
    }

    pub fn from_shared(model: Arc<dyn ModelAdapter>, tools: impl ToolDispatcher + 'static) -> Self {
        Self {
            model,
            tools: Arc::new(tools),
            member: None,
            collaboration: None,
            approval_timeout: Duration::from_secs(300),
            step_limit: None,
            system_prompt: "You are a helpful assistant.".into(),
            permission: PermissionPolicy::new(PermissionMode::Yolo),
            approval: None,
            context_budget: ContextBudget::default(),
            knowledge: None,
            turn_images: Vec::new(),
            input_images: Vec::new(),
            context_window: 0,
            model_label: None,
        }
    }

    pub fn without_tools(model: Box<dyn ModelAdapter>) -> Self {
        Self::new(model, NoTools)
    }

    /// Opt into an explicit step cap. Normal agent turns have no built-in
    /// limit (matching dsh); this is only for bounded embedded harnesses such
    /// as collaboration workers.
    pub fn with_step_limit(mut self, limit: Option<usize>) -> Self {
        self.step_limit = limit.map(|limit| limit.max(1));
        self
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

    /// Attach user-provided images to the next user turn and persist them in
    /// the session alongside the user message.
    pub fn with_input_images(mut self, images: Vec<ModelImage>) -> Self {
        self.input_images = images;
        self
    }

    pub fn with_context_budget(mut self, budget: ContextBudget) -> Self {
        self.context_budget = budget.normalized();
        self
    }

    /// Enable persisted usage samples for context-meter display. `0` disables
    /// usage recording.
    pub fn with_context_window(mut self, context_window: usize) -> Self {
        self.context_window = context_window;
        self
    }

    /// Model name recorded with usage samples; defaults to the adapter name.
    pub fn with_model_label(mut self, label: impl Into<String>) -> Self {
        self.model_label = Some(label.into());
        self
    }

    pub fn step_limit(&self) -> Option<usize> {
        self.step_limit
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

    /// Run one turn for a persisted peer message. The incoming message is
    /// recorded as untrusted `PeerMessage` data instead of a user prompt.
    pub fn run_peer_message_stream_with_cancel(
        &self,
        session: &mut Session,
        message: PeerMessageInput,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<TurnEndReason> {
        if cancellation.is_cancelled() {
            return Self::finish_turn(session, Err(AgentError::Cancelled), on_event);
        }
        if self.collaboration.is_some() || session.collaboration.is_some() {
            return Err(AgentError::InvalidEvent(
                "peer message requires a plain company session".into(),
            ));
        }
        session.append(SessionEvent::PeerMessage {
            message_id: message.message_id,
            sender_employee_id: message.sender_employee_id,
            sender_name: message.sender_name,
            body: message.body,
        });
        let result = self.run_steps(session, None, on_event, cancellation);
        Self::finish_turn(session, result, on_event)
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
        child.step_limit = self.step_limit.map(|limit| limit.min(32));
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
            if self.input_images.is_empty() {
                session.append(SessionEvent::User { text });
            } else {
                session.append(SessionEvent::UserWithImages {
                    text,
                    images: self.input_images.clone(),
                });
            }
        }
        let mut step = 0usize;
        loop {
            if self.step_limit.is_some_and(|limit| step >= limit) {
                return Ok(TurnEndReason::MaxSteps);
            }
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
            let request_started = Instant::now();
            let mut first_delta_at: Option<Instant> = None;
            let response = self.model.complete_stream_with_cancel(
                &request,
                &mut |event| {
                    if matches!(
                        event,
                        ModelStreamEvent::TextDelta(_)
                            | ModelStreamEvent::ReasoningDelta(_)
                            | ModelStreamEvent::ToolCallDelta(_)
                    ) && first_delta_at.is_none()
                    {
                        first_delta_at = Some(Instant::now());
                    }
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
            let response_finished = Instant::now();
            let decode_ms = response_finished
                .duration_since(first_delta_at.unwrap_or(request_started))
                .as_millis() as u64;

            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            self.record_usage(session, &request, &response, decode_ms);

            let used_tool = self.apply_response_with_cancel(
                session,
                response,
                &request.tools,
                on_event,
                cancellation,
            )?;
            if used_tool {
                step += 1;
                continue;
            }
            if let Some(member) = &self.member {
                let more_steps = self.step_limit.is_none_or(|limit| step + 1 < limit);
                if !member.settled(more_steps)? {
                    step += 1;
                    continue;
                }
            }
            return Ok(TurnEndReason::Completed);
        }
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

    fn record_usage(
        &self,
        session: &mut Session,
        request: &ModelRequest,
        response: &ModelResponse,
        decode_ms: u64,
    ) {
        if self.context_window == 0 {
            return;
        }
        let Some(usage) = &response.usage else {
            return;
        };
        let breakdown = crate::token_meter::request_breakdown(&request.messages, &request.tools);
        let model = self
            .model_label
            .clone()
            .unwrap_or_else(|| self.model.name().to_owned());
        session.append(SessionEvent::Usage {
            model,
            context_window: self.context_window,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            decode_ms,
            system_tokens: breakdown.system_tokens,
            tools_tokens: breakdown.tools_tokens,
            message_tokens: breakdown.message_tokens,
        });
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
            && let Some(index) = messages.iter().rposition(|message| {
                matches!(
                    message,
                    Message::User { .. } | Message::UserWithImages { .. }
                )
            })
        {
            match &mut messages[index] {
                Message::User { text } => {
                    let text = text.clone();
                    messages[index] = Message::UserWithImages {
                        text,
                        images: self.turn_images.clone(),
                    };
                }
                Message::UserWithImages { images, .. } => {
                    images.extend(self.turn_images.iter().cloned());
                }
                _ => {}
            }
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
mod tests;
