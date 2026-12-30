use super::*;

impl AgentLoop {
    pub(super) fn fire_before_turn(&self, session: &Session) {
        if let Some(hook) = &self.turn_hook {
            hook.before_turn(&TurnHookPayload {
                session_id: session.id().clone(),
                model: self.model.name().to_owned(),
                message_count: session.len(),
            });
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
        append_turn_end(session, &reason);
        if let Some(hook) = &self.turn_hook {
            hook.after_turn(
                &TurnHookPayload {
                    session_id: session.id().clone(),
                    model: self.model.name().to_owned(),
                    message_count: session.len(),
                },
                &reason,
            );
        }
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
        TurnEndReason::Error => "error",
        TurnEndReason::ContextOverflow => "context_overflow",
    };
    session.append(SessionEvent::TurnEnd {
        reason: text.to_string(),
    });
}
