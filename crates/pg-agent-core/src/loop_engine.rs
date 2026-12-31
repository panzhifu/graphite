use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod budget;
mod compaction;
mod interjection;
mod mock;
pub use interjection::format_interjection;
mod repeat_guard;
mod turn;
mod types;

pub use budget::TurnBudget;
use budget::{BudgetTracker, apply_resource_check};
use compaction::is_context_overflow_error;
pub use mock::MockModelAdapter;
use repeat_guard::LoopGuards;

struct TurnState {
    guards: LoopGuards,
    budget: BudgetTracker,
}

impl TurnState {
    fn new(budget: TurnBudget) -> Self {
        Self {
            guards: LoopGuards::new(),
            budget: BudgetTracker::new(budget),
        }
    }
}

use pg_hooks::HookRuntime;

use crate::{
    ApprovalRequest,
    cancel::CancellationToken,
    collaboration::{Collaboration, Member, Supervisor},
    context::ContextBudget,
    error::{AgentError, AgentResult},
    interjection::InterjectionBuffer,
    permission::{ApprovalResolver, PermissionDecision, PermissionMode, PermissionPolicy},
    session::{Session, SessionEvent, ToolCallId},
    streaming::{AgentStreamEvent, ModelStreamEvent},
    tool::{NoTools, ToolDispatcher, ToolInvocation, ToolPreflight, ToolSpec},
    vision::ModelImage,
};

pub use types::{
    ModelAction, ModelRequest, ModelResponse, PeerMessageInput, RemoteCompaction,
    RemoteCompactionKind, RemoteCompactionResponse, StopReason, TokenUsage, TurnEndReason,
};

const COMPACTION_INSTRUCTION: &str = "You are a compaction engine for an AI coding assistant. Condense the conversation ABOVE into a structured checkpoint so another model can continue the work without missing essential context. If a previous checkpoint summary is provided, merge it with the new conversation and preserve all still-valid details instead of dropping them. Output ONLY Markdown with these sections in order:\n\n## Goal\n## Constraints & Preferences\n## Progress\n### Done\n### In Progress\n### Blocked\n## Key Decisions\n## Next Steps\n## Critical Context\n\nUse terse bullets and preserve exact file paths, line ranges, file hashes, commands, errors, identifiers, conclusions, pending deliverables and user preferences. Do not mention this summarization request and do not call tools. Preserve design decisions, rejected alternatives, constraints and acceptance criteria when present.";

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
    /// Provider-side opaque compaction checkpoint, replayed verbatim to the
    /// same Responses backend.
    RemoteCompaction {
        kind: RemoteCompactionKind,
        id: Option<String>,
        encrypted_content: String,
    },
}

pub trait ModelAdapter: Send + Sync {
    fn name(&self) -> &str;

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse>;

    /// Whether this adapter can use provider-side Responses compaction (`compaction_trigger`).
    fn supports_remote_compaction(&self) -> bool {
        false
    }

    /// Run one provider-side compaction request and return its opaque checkpoint.
    fn remote_compact(&self, _request: &ModelRequest) -> AgentResult<RemoteCompactionResponse> {
        Err(AgentError::InvalidArguments(
            "remote compaction is not supported by this model adapter".into(),
        ))
    }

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
    turn_budget: TurnBudget,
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
    interjections: Option<InterjectionBuffer>,
    context_window: usize,
    model_label: Option<String>,
    hooks: Option<HookRuntime>,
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
            turn_budget: self.turn_budget,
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
            interjections: None,
            context_window: self.context_window,
            model_label: self.model_label.clone(),
            hooks: self.hooks.clone(),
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
            step_limit: None,
            turn_budget: TurnBudget::interactive(),
            system_prompt: "You are a helpful assistant.".into(),
            permission: PermissionPolicy::new(PermissionMode::Yolo),
            approval: None,
            context_budget: ContextBudget::default(),
            context_spec: None,
            knowledge: None,
            turn_images: Vec::new(),
            input_images: Vec::new(),
            interjections: None,
            context_window: 0,
            model_label: None,
            hooks: None,
            two_pass_compaction: false,
        }
    }

    pub fn without_tools(model: Box<dyn ModelAdapter>) -> Self {
        Self::new(model, NoTools)
    }

    /// Drops the host's interjection buffer while keeping the loop
    /// configuration, for derived loops such as subagents that must not drain
    /// the parent's interjections.
    pub(crate) fn without_interjections(mut self) -> Self {
        self.interjections = None;
        self
    }

    /// Opt into an explicit step cap. Normal agent turns have no built-in
    /// limit (matching dsh); this is only for bounded embedded harnesses such
    /// as collaboration workers.
    pub fn with_step_limit(mut self, limit: Option<usize>) -> Self {
        self.step_limit = limit.map(|limit| limit.max(1));
        self
    }

    /// Set the per-turn resource budget. Defaults to [`TurnBudget::interactive`].
    pub fn with_turn_budget(mut self, budget: TurnBudget) -> Self {
        self.turn_budget = budget;
        self
    }

    pub fn turn_budget(&self) -> TurnBudget {
        self.turn_budget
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

    /// Deliver in-flight interjections into this turn at the next step
    /// boundary instead of ending it. The host keeps the same handle to push
    /// and reclaim unsent text. Derived loops (cloned for collaboration
    /// members or subagents) never inherit the handle.
    pub fn with_interjections(mut self, interjections: InterjectionBuffer) -> Self {
        self.interjections = Some(interjections);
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

    pub fn with_hooks(mut self, hooks: HookRuntime) -> Self {
        self.hooks = Some(hooks);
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
        if let Err(error) = self.fire_lifecycle_hooks(session) {
            return self.finish_turn(session, Err(error), on_event);
        }
        session.append(SessionEvent::PeerMessage {
            message_id: message.message_id,
            sender_employee_id: message.sender_employee_id,
            sender_name: message.sender_name,
            body: message.body,
        });
        let result = self.run_steps(session, None, on_event, cancellation);
        self.finish_turn(session, result, on_event)
    }

    /// Run a turn whose user input (and any explicit command context events)
    /// has already been appended to `session` by the host.
    pub fn run_ready_turn_stream_with_cancel(
        &self,
        session: &mut Session,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<TurnEndReason> {
        if cancellation.is_cancelled() {
            return self.finish_turn(session, Err(AgentError::Cancelled), on_event);
        }
        if self.collaboration.is_some() || session.collaboration.is_some() {
            return Err(AgentError::InvalidEvent(
                "ready turn requires a plain company session".into(),
            ));
        }
        if let Err(error) = self.fire_lifecycle_hooks(session) {
            return self.finish_turn(session, Err(error), on_event);
        }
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
        if let Err(error) = self.fire_lifecycle_hooks(session) {
            return self.finish_turn(session, Err(error), on_event);
        }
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
        self.interjections = None;
        let bound = self.bind(member);
        if let Err(error) = bound.fire_lifecycle_hooks(session) {
            return bound.finish_turn(session, Err(error), on_event);
        }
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
        let mut turn_state = TurnState::new(self.turn_budget);
        let mut overflow_retries = 0usize;
        let hard_step_limit = match (self.step_limit, self.turn_budget.hard_steps) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (limit, None) | (None, limit) => limit,
        };
        loop {
            if hard_step_limit.is_some_and(|limit| step >= limit) {
                return Ok(TurnEndReason::MaxSteps);
            }
            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            if let Some(text) = turn_state.budget.soft_step_warning(step) {
                session.append(SessionEvent::System { text });
            }
            if let Some(reason) = apply_resource_check(session, turn_state.budget.check_resources())
            {
                return Ok(reason);
            }

            if let Some(member) = &self.member {
                member.admit(session);
            }
            if let Some(spec) = self.context_spec {
                let summary_tokens = self.compact_if_needed(session, &spec, cancellation, false)?;
                turn_state.budget.add_tokens(summary_tokens);
                if let Some(reason) =
                    apply_resource_check(session, turn_state.budget.check_resources())
                {
                    return Ok(reason);
                }
            }
            interjection::inject(self.interjections.as_ref(), session, on_event)?;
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
                        let summary_tokens =
                            self.compact_if_needed(session, &spec, cancellation, true)?;
                        turn_state.budget.add_tokens(summary_tokens);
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
            let response_tokens = response.usage.as_ref().map_or(0, TokenUsage::total);
            turn_state.budget.add_tokens(response_tokens);

            let used_tool = self.apply_response_with_cancel(
                session,
                response,
                &request.tools,
                on_event,
                cancellation,
                &mut turn_state,
            )?;
            if let Some(reason) = apply_resource_check(session, turn_state.budget.check_resources())
            {
                return Ok(reason);
            }
            if used_tool {
                step += 1;
                continue;
            }
            if let Some(member) = &self.member {
                let more_steps = hard_step_limit.is_none_or(|limit| step + 1 < limit);
                if !member.settled(more_steps)? {
                    step += 1;
                    continue;
                }
            }
            // Input queued while the final request was in flight keeps the turn
            // open instead of waiting for the host to start another one.
            if self
                .interjections
                .as_ref()
                .is_some_and(InterjectionBuffer::has_items)
            {
                step += 1;
                continue;
            }
            return Ok(TurnEndReason::Completed);
        }
    }

    // The lead's end marker follows supervision, including any input that
    // arrived during cancellation or while the last step exhausted its budget.
}

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod remote_compaction_tests;
#[cfg(test)]
mod tests;
