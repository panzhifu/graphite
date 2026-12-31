use pg_hooks::{HookDecision, HookEvent};
use serde_json::json;

use super::*;

impl AgentLoop {
    pub(super) fn fire_lifecycle_hooks(&self, session: &mut Session) -> AgentResult<()> {
        let Some(hooks) = &self.hooks else {
            return Ok(());
        };
        if session.is_empty() {
            self.dispatch_lifecycle_hook(hooks, HookEvent::SessionStart, session, json!({}))?;
        }
        self.dispatch_lifecycle_hook(
            hooks,
            HookEvent::BeforeTurn,
            session,
            json!({
                "model": self.model.name(),
                "message_count": session.len(),
            }),
        )
    }

    fn dispatch_lifecycle_hook(
        &self,
        hooks: &HookRuntime,
        event: HookEvent,
        session: &mut Session,
        arguments: serde_json::Value,
    ) -> AgentResult<()> {
        if hooks.runnable_count(event, None) == 0 {
            return Ok(());
        }
        let result = hooks.dispatch(event, None, arguments, session.id().as_str());
        for context in result.additional_context {
            session.append(SessionEvent::System { text: context });
        }
        match result.decision {
            HookDecision::Allow => Ok(()),
            HookDecision::Deny(reason) => {
                Err(AgentError::InvalidEvent(format!("hook denied: {reason}")))
            }
            HookDecision::Ask(reason) => Err(AgentError::InvalidEvent(format!(
                "hook requires approval: {reason}"
            ))),
        }
    }

    pub(super) fn finish_turn(
        &self,
        session: &mut Session,
        result: AgentResult<TurnEndReason>,
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason> {
        let reason = match &result {
            Ok(reason) => reason.clone(),
            Err(AgentError::Cancelled) => TurnEndReason::Cancelled,
            Err(_) => TurnEndReason::Error,
        };
        if let Some(hooks) = &self.hooks
            && hooks.runnable_count(HookEvent::AfterTurn, None) > 0
        {
            let dispatch = hooks.dispatch(
                HookEvent::AfterTurn,
                None,
                json!({
                    "model": self.model.name(),
                    "message_count": session.len(),
                    "outcome": format!("{reason:?}"),
                }),
                session.id().as_str(),
            );
            for context in dispatch.additional_context {
                session.append(SessionEvent::System { text: context });
            }
        }
        append_turn_end(session, &reason);
        let event_result = on_event(AgentStreamEvent::TurnEnd(reason));
        if result.is_ok() {
            event_result?;
        }
        result
    }
}

fn append_turn_end(session: &mut Session, reason: &TurnEndReason) {
    let text = match reason {
        TurnEndReason::Completed => "completed",
        TurnEndReason::MaxSteps => "max_steps",
        TurnEndReason::Cancelled => "cancelled",
        TurnEndReason::Stalled => "stalled",
        TurnEndReason::BudgetExhausted => "budget_exhausted",
        TurnEndReason::Error => "error",
        TurnEndReason::ContextOverflow => "context_overflow",
    };
    session.append(SessionEvent::TurnEnd {
        reason: text.to_string(),
    });
}

impl AgentLoop {
    pub(super) fn apply_response_with_cancel(
        &self,
        session: &mut Session,
        response: ModelResponse,
        offered: &[ToolSpec],
        on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
        state: &mut super::TurnState,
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
                ModelAction::ToolCall {
                    name,
                    mut arguments,
                } => {
                    used_tool = true;
                    if self.member.is_some() && name.trim().is_empty() {
                        return Err(AgentError::InvalidArguments("empty tool name".into()));
                    }
                    let repeat_name = name.clone();
                    let repeat_reminder = if self.member.is_none() {
                        state.guards.repeat.record(&repeat_name, &arguments)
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
                            let _ = state.guards.failures.record(&name, true);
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
                    let mut preflight_denied: Option<String> = None;
                    let mut preflight_context: Option<String> = None;
                    let mut preflight_approved = false;
                    let preflight = {
                        let preflight_call = ToolInvocation {
                            name: &name,
                            arguments: &arguments,
                            session_id: session.id(),
                            call_id: &call_id,
                            cancellation,
                            progress: Some(&progress),
                            member: self.member.as_ref(),
                            agent: self.member.as_ref().map(Member::path),
                        };
                        self.tools.preflight(&preflight_call)
                    };
                    match preflight {
                        ToolPreflight::Allow => {}
                        ToolPreflight::AllowWithContext(context) => {
                            preflight_context = Some(context);
                        }
                        ToolPreflight::Deny(reason) => preflight_denied = Some(reason),
                        ToolPreflight::Ask(reason) => {
                            let approval_call = ToolInvocation {
                                name: &name,
                                arguments: &arguments,
                                session_id: session.id(),
                                call_id: &call_id,
                                cancellation,
                                progress: Some(&progress),
                                member: self.member.as_ref(),
                                agent: self.member.as_ref().map(Member::path),
                            };
                            let approval_started = Instant::now();
                            let granted = self.request_explicit_approval(&approval_call);
                            state.budget.pause_approval(approval_started.elapsed());
                            let granted = granted?;
                            if !granted || cancellation.is_cancelled() {
                                preflight_denied = Some(format!("permission denied: {reason}"));
                            } else {
                                preflight_approved = true;
                            }
                        }
                        ToolPreflight::Updated {
                            arguments: updated,
                            context,
                        } => {
                            arguments = updated;
                            preflight_context = context;
                        }
                    }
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
                    let (allowed, unavailable) = if let Some(reason) = preflight_denied {
                        (false, Some(reason))
                    } else {
                        match spec {
                            Some(spec) => (
                                self.authorize(&call, spec, preflight_approved, &mut state.budget)?,
                                None,
                            ),
                            None => (false, self.tools.unavailable_reason(&name)),
                        }
                    };
                    if cancellation.is_cancelled() {
                        return Err(AgentError::Cancelled);
                    }
                    let (output, ok) = if allowed {
                        let result = self.tools.execute_with(&call);
                        let result = self.tools.postflight(&call, result);
                        let result = match result {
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
                    if let Some(context) = preflight_context {
                        session.append(SessionEvent::System {
                            text: format!("Hook context: {context}"),
                        });
                    }
                    let failure_reminder = if self.member.is_none() {
                        let failed = !ok || repeat_guard::output_reports_diagnosis(&output);
                        state.guards.failures.record(&name, failed)
                    } else {
                        None
                    };
                    let output_reminder = if self.member.is_none() && ok {
                        state.guards.outputs.record(&name, &output)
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
                    if let Some(text) = output_reminder {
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

    fn authorize(
        &self,
        call: &ToolInvocation<'_>,
        spec: &ToolSpec,
        preflight_approved: bool,
        budget: &mut super::budget::BudgetTracker,
    ) -> AgentResult<bool> {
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
            PermissionDecision::Ask if preflight_approved => {
                Ok(!call.cancellation.is_cancelled() && current())
            }
            PermissionDecision::Ask => {
                let approval_started = Instant::now();
                let granted = self.request_tool_approval(call);
                budget.pause_approval(approval_started.elapsed());
                let granted = granted?;
                Ok(granted && !call.cancellation.is_cancelled() && current())
            }
        }
    }

    fn request_explicit_approval(&self, call: &ToolInvocation<'_>) -> AgentResult<bool> {
        let Some(approval) = &self.approval else {
            return Ok(false);
        };
        let Some(expires_at) = Instant::now().checked_add(self.approval_timeout) else {
            return Ok(false);
        };
        let granted = match call.agent {
            Some(agent) => approval.approve_explicit_for(
                agent,
                call.name,
                call.arguments,
                call.cancellation,
            )?,
            None => approval.approve_explicit(call.name, call.arguments)?,
        };
        Ok(granted && Instant::now() < expires_at)
    }

    fn request_tool_approval(&self, call: &ToolInvocation<'_>) -> AgentResult<bool> {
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
        Ok(granted && Instant::now() < expires_at)
    }

    pub(super) fn record_usage(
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
