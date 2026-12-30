use crate::{
    error::AgentResult,
    interjection::InterjectionBuffer,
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

/// Appends all in-flight interjections before the next model request and emits
/// one batch event so the host can convert them in order.
pub(super) fn inject(
    interjections: Option<&InterjectionBuffer>,
    session: &mut Session,
    on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
) -> AgentResult<()> {
    let Some(interjections) = interjections else {
        return Ok(());
    };
    let items = interjections.drain();
    if items.is_empty() {
        return Ok(());
    }
    for (_, input) in &items {
        let formatted = format_interjection(&input.text);
        if input.images.is_empty() {
            session.append(SessionEvent::User { text: formatted });
        } else {
            session.append(SessionEvent::UserWithImages {
                text: formatted,
                images: input.images.clone(),
            });
        }
    }
    on_event(AgentStreamEvent::InterjectionsDelivered { items })
}
