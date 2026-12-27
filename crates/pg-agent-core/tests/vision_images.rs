use pg_agent_core::{
    AgentLoop, AgentResult, Message, ModelAdapter, ModelImage, ModelRequest, ModelResponse,
    NoTools, Session, SessionId,
};
use std::sync::{Arc, Mutex};

struct RecordingAdapter {
    seen: Arc<Mutex<Option<ModelRequest>>>,
}

impl ModelAdapter for RecordingAdapter {
    fn name(&self) -> &str {
        "recording"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        *self.seen.lock().unwrap() = Some(request.clone());
        Ok(ModelResponse::text("done"))
    }

    fn complete_stream(
        &self,
        request: &ModelRequest,
        _on_event: &mut dyn FnMut(pg_agent_core::ModelStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<ModelResponse> {
        self.complete(request)
    }
}

#[test]
fn turn_images_attach_to_latest_user_message_and_stay_out_of_session() {
    let seen = Arc::new(Mutex::new(None));
    let engine = AgentLoop::new(Box::new(RecordingAdapter { seen: seen.clone() }), NoTools)
        .with_step_limit(Some(2))
        .with_turn_images(vec![ModelImage::new("image/png", "AAAA")]);
    let mut session = Session::new(SessionId::new("vision"));
    engine.run_turn(&mut session, "look at yourself").unwrap();
    let request = seen.lock().unwrap().clone().unwrap();
    assert!(matches!(
        request.messages.last(),
        Some(Message::UserWithImages { text, images })
            if text == "look at yourself"
                && images.len() == 1
                && images[0].mime == "image/png"
                && images[0].data == "AAAA"
    ));
    assert!(session.events().all(|event| !matches!(
        event,
        pg_agent_core::SessionEvent::User { text } if text.contains("AAAA")
    )));
}

#[test]
fn input_images_are_persisted_and_combined_with_turn_images() {
    let seen = Arc::new(Mutex::new(None));
    let engine = AgentLoop::new(Box::new(RecordingAdapter { seen: seen.clone() }), NoTools)
        .with_step_limit(Some(2))
        .with_input_images(vec![ModelImage::new("image/png", "USER")])
        .with_turn_images(vec![ModelImage::new("image/png", "SELF")]);
    let mut session = Session::new(SessionId::new("vision-input"));
    engine.run_turn(&mut session, "look at this").unwrap();
    let request = seen.lock().unwrap().clone().unwrap();
    assert!(matches!(
        request.messages.last(),
        Some(Message::UserWithImages { text, images })
            if text == "look at this"
                && images.len() == 2
                && images[0].data == "USER"
                && images[1].data == "SELF"
    ));
    let persisted: Vec<_> = session
        .events()
        .filter(|event| matches!(event, pg_agent_core::SessionEvent::UserWithImages { .. }))
        .collect();
    assert_eq!(persisted.len(), 1);
    let jsonl = session.to_jsonl().unwrap();
    assert!(jsonl.contains("USER"));
    let mut reloaded = Session::from_jsonl(&jsonl).unwrap();
    reloaded.header.id = session.header.id.clone();
    assert_eq!(reloaded, session);
}
