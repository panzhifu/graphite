use crate::{
    error::AgentResult,
    pending::PendingInput,
    session::{Session, SessionEvent},
    streaming::AgentStreamEvent,
};

const LARGE_PROMPT_THRESHOLD_CHARS: usize = 25_000;

/// Wrap a mid-turn user message with the canonical query envelope and a
/// reminder to finish in-flight work after replying to the user.
pub fn format_interjection(text: &str) -> String {
    let truncated: String = if text.chars().count() > LARGE_PROMPT_THRESHOLD_CHARS {
        let mut out: String = text.chars().take(LARGE_PROMPT_THRESHOLD_CHARS).collect();
        out.push_str("... [truncated]");
        out
    } else {
        text.to_owned()
    };
    format!(
        "The user sent a message while you were working:\n<user_query>\n{truncated}\n</user_query>\nIf the user is asking for a response, address the user first. After replying, complete any unfinished tasks from previous turns."
    )
}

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
        let formatted = format_interjection(&input.text);
        if input.images.is_empty() {
            session.append(SessionEvent::User { text: formatted });
        } else {
            session.append(SessionEvent::UserWithImages {
                text: formatted,
                images: input.images.clone(),
            });
        }
        on_event(AgentStreamEvent::InputInjected { id, input })?;
    }
    Ok(())
}
