use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod compaction;
mod mock;
mod pending_input;
pub use pending_input::format_interjection;
mod repeat_guard;
mod turn;
mod types;

use compaction::is_context_overflow_error;
pub use mock::MockModelAdapter;
use repeat_guard::LoopGuards;

use crate::{
    ApprovalRequest,
    cancel::CancellationToken,
    collaboration::{Collaboration, Member, Supervisor},
    context::ContextBudget,
    error::{AgentError, AgentResult},
    pending::PendingInput,
    permission::{ApprovalResolver, PermissionDecision, PermissionMode, PermissionPolicy},
    session::{Session, SessionEvent, ToolCallId},
    streaming::{AgentStreamEvent, ModelStreamEvent},
    tool::{NoTools, ToolDispatcher, ToolInvocation, ToolSpec},
    vision::ModelImage,
};

pub use types::{
    ModelAction, ModelRequest, ModelResponse, PeerMessageInput, StopReason, TokenUsage,
    TurnEndReason, TurnHook, TurnHookPayload,
};

pub const DEFAULT_MAX_STEPS: usize = 60;

const COMPACTION_INSTRUCTION: &str = "You are a compaction engine for an AI coding assistant. Condense the conversation ABOVE into a structured checkpoint so another model can continue the work without missing essential context. Output ONLY Markdown with these sections in order:\n\n## Goal\n## Constraints & Preferences\n## Progress\n### Done\n### In Progress\n### Blocked\n## Key Decisions\n## Next Steps\n## Critical Context\n\nUse terse bullets and preserve exact file paths, commands, errors, identifiers and user preferences. Do not mention this summarization request and do not call tools.";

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
    context_spec: Option<crate::ContextSpec>,
    knowledge: Option<crate::Knowledge>,
    turn_images: Vec<ModelImage>,
    input_images: Vec<ModelImage>,
    pending_input: Option<PendingInput>,
    context_window: usize,
    model_label: Option<String>,
    turn_hook: Option<Arc<dyn TurnHook>>,
    two_pass_compaction: bool,
}

/// Cloning copies the loop configuration but never the host's pending input:
/// the queue belongs to the turn the host started, so collaboration members
/// and subagents built from a clone cannot drain it.
impl Clone for AgentLoop {
    fn clone(&self) -> Self {
        Self {
            model: self.model.clone(),
            tools: self.tools.clone(),
            step_limit: self.step_limit,
            system_prompt: self.system_prompt.clone(),
            permission: self.permission,
            approval: self.approval.clone(),
            collaboration: self.collaboration.clone(),
            member: self.member.clone(),
            approval_timeout: self.approval_timeout,
            context_budget: self.context_budget,
            context_spec: self.context_spec,
            knowledge: self.knowledge.clone(),
            turn_images: self.turn_images.clone(),
            input_images: self.input_images.clone(),
            pending_input: None,
            context_window: self.context_window,
            model_label: self.model_label.clone(),
            turn_hook: self.turn_hook.clone(),
            two_pass_compaction: self.two_pass_compaction,
        }
    }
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
            step_limit: Some(DEFAULT_MAX_STEPS),
            system_prompt: "You are a helpful assistant.".into(),
            permission: PermissionPolicy::new(PermissionMode::Yolo),
            approval: None,
            context_budget: ContextBudget::default(),
            context_spec: None,
            knowledge: None,
            turn_images: Vec::new(),
            input_images: Vec::new(),
            pending_input: None,
            context_window: 0,
            model_label: None,
            turn_hook: None,
            two_pass_compaction: false,
        }
    }

    pub fn without_tools(model: Box<dyn ModelAdapter>) -> Self {
        Self::new(model, NoTools)
    }

    /// Drops the host's pending input while keeping the loop configuration, for
    /// derived loops such as subagents that must not drain the parent's queue.
    pub(crate) fn without_pending_input(mut self) -> Self {
        self.pending_input = None;
        self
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

    /// Deliver queued user input into this turn at the next step boundary
    /// instead of ending it. The host keeps the same handle to queue, cancel
    /// and reclaim input while the loop runs. Derived loops (cloned for
    /// collaboration members or subagents) never inherit the handle.
    pub fn with_pending_input(mut self, pending: PendingInput) -> Self {
        self.pending_input = Some(pending);
        self
    }

    pub fn with_context_budget(mut self, budget: ContextBudget) -> Self {
        self.context_budget = budget.normalized();
        self
    }

    /// Enable adaptive token-budget compaction for this agent loop.
    pub fn with_context_spec(mut self, spec: crate::ContextSpec) -> Self {
        self.context_spec = Some(spec);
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

    pub fn with_turn_hook(mut self, hook: impl TurnHook + 'static) -> Self {
        self.turn_hook = Some(Arc::new(hook));
        self
    }

    pub fn with_two_pass_compaction(mut self, enabled: bool) -> Self {
        self.two_pass_compaction = enabled;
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
            return self.finish_turn(session, Err(AgentError::Cancelled), on_event);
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
        self.fire_before_turn(session);
        let result = self.run_steps(session, None, on_event, cancellation);
        self.finish_turn(session, result, on_event)
    }

    pub fn run_turn_stream_with_cancel(
        &self,
        session: &mut Session,
        input: impl Into<String>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<TurnEndReason> {
        if cancellation.is_cancelled() {
            return self.finish_turn(session, Err(AgentError::Cancelled), on_event);
        }

        let input = Some(input.into());
        self.fire_before_turn(session);
        let Some(config) = &self.collaboration else {
            if session.collaboration.is_some() {
                return Err(AgentError::InvalidEvent(
                    "collaboration scope required".into(),
                ));
            }
            let result = self.run_steps(session, input, on_event, cancellation);
            return self.finish_turn(session, result, on_event);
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
        self.finish_turn(session, result, on_event)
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
        self.pending_input = None;
        let bound = self.bind(member);
        bound.fire_before_turn(session);
        let result = bound.run_steps(session, None, on_event, cancellation);
        bound.finish_turn(session, result, on_event)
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
        let mut guards = LoopGuards::new();
        let mut overflow_retries = 0usize;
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
            if let Some(spec) = self.context_spec {
                self.compact_if_needed(session, &spec, cancellation, false)?;
            }
            pending_input::inject(self.pending_input.as_ref(), session, on_event)?;
            let request = self.build_request(session)?;
            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            let request_started = Instant::now();
            let mut first_delta_at: Option<Instant> = None;
            let response = match self.model.complete_stream_with_cancel(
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
            ) {
                Ok(response) => response,
                Err(error) if self.member.is_none() && is_context_overflow_error(&error) => {
                    if overflow_retries == 0
                        && let Some(spec) = self.context_spec
                    {
                        self.compact_if_needed(session, &spec, cancellation, true)?;
                        overflow_retries += 1;
                        continue;
                    }
                    return Ok(TurnEndReason::ContextOverflow);
                }
                Err(error) => return Err(error),
            };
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
                &mut guards,
            )?;
            if used_tool {
                if guards.stalled() {
                    return Ok(TurnEndReason::Stalled);
                }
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
            // Input queued while the final request was in flight keeps the turn
            // open instead of waiting for the host to start another one.
            if self
                .pending_input
                .as_ref()
                .is_some_and(PendingInput::has_items)
            {
                step += 1;
                continue;
            }
            return Ok(TurnEndReason::Completed);
        }
    }

    // The lead's end marker follows supervision, including any input that
    // arrived during cancellation or while the last step exhausted its budget.
    fn apply_response_with_cancel(
        &self,
        session: &mut Session,
        response: ModelResponse,
        offered: &[ToolSpec],
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
        guards: &mut LoopGuards,
    ) -> AgentResult<bool> {
        let truncated = response.stop_reason == StopReason::Length;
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
                    let repeat_name = name.clone();
                    let repeat_reminder = if self.member.is_none() {
                        guards.repeat.record(&repeat_name, &arguments)
                    } else {
                        None
                    };
                    on_event(AgentStreamEvent::ToolCall {
                        name: name.clone(),
                        arguments: arguments.clone(),
                    })?;

                    let call_id = ToolCallId::generate();
                    if truncated {
                        let output = "TOOL_CALL_TRUNCATED: model stopped at its token limit before this tool call was complete; it was not executed. Retry with a smaller payload or split the request into smaller steps.";
                        if self.member.is_none() {
                            let _ = guards.failures.record(&name, true);
                        }
                        session.append(SessionEvent::ToolCall {
                            id: call_id.clone(),
                            name: name.clone(),
                            arguments,
                        });
                        on_event(AgentStreamEvent::ToolResult {
                            name: name.clone(),
                            ok: false,
                            output: output.into(),
                        })?;
                        session.append(SessionEvent::ToolResult {
                            call_id,
                            name,
                            output: output.into(),
                            ok: false,
                        });
                        continue;
                    }
                    let progress_cell = std::cell::RefCell::new(&mut *on_event);
                    let progress = |progress: pg_tool_api::ToolProgress| {
                        let Ok(mut emit) = progress_cell.try_borrow_mut() else {
                            return;
                        };
                        let _ = emit(AgentStreamEvent::ToolProgress {
                            name: name.clone(),
                            progress,
                        });
                    };
                    let call = ToolInvocation {
                        name: &name,
                        arguments: &arguments,
                        session_id: session.id(),
                        call_id: &call_id,
                        cancellation,
                        progress: Some(&progress),
                        member: self.member.as_ref(),
                        agent: self.member.as_ref().map(Member::path),
                    };
                    let spec = offered.iter().find(|spec| spec.name == name);
                    let (allowed, unavailable) = match spec {
                        Some(spec) => (self.authorize(&call, spec)?, None),
                        None => (false, self.tools.unavailable_reason(&name)),
                    };
                    if cancellation.is_cancelled() {
                        return Err(AgentError::Cancelled);
                    }
                    let (output, ok) = if allowed {
                        let result = match self.tools.execute_with(&call) {
                            Ok(output) => (output, true),
                            Err(AgentError::UnknownTool(_)) => ("permission denied".into(), false),
                            Err(error) => (error.to_string(), false),
                        };
                        let loaded = self.tools.drain_loaded_tools();
                        if !loaded.is_empty() {
                            session.append(SessionEvent::ToolsLoaded { tools: loaded });
                        }
                        result
                    } else {
                        (
                            unavailable.unwrap_or_else(|| "permission denied".into()),
                            false,
                        )
                    };
                    let failure_reminder = if self.member.is_none() {
                        let failed = !ok || repeat_guard::output_reports_diagnosis(&output);
                        guards.failures.record(&name, failed)
                    } else {
                        None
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
                    if let Some(text) = failure_reminder {
                        session.append(SessionEvent::System { text });
                    }
                    if let Some(text) = repeat_reminder {
                        session.append(SessionEvent::System { text });
                    }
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
}

#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod tests;
