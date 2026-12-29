use crate::{
    error::AgentResult,
    pending::PendingInput,
    session::{Session, SessionEvent},
    streaming::AgentStreamEvent,
};

/// Appends queued user messages after compaction so their text stays
/// verbatim in the context the next request is built from.
pub(super) fn inject(
    pending: Option<&PendingInput>,
    session: &mut Session,
    on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
) -> AgentResult<()> {
    let Some(pending) = pending else {
        return Ok(());
    };
    for (id, input) in pending.drain() {
        if input.images.is_empty() {
            session.append(SessionEvent::User {
                text: input.text.clone(),
            });
        } else {
            session.append(SessionEvent::UserWithImages {
                text: input.text.clone(),
                images: input.images.clone(),
            });
        }
        on_event(AgentStreamEvent::InputInjected { id, input })?;
    }
    Ok(())
}
