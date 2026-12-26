use pg_agent_core::{
    AgentLoop, AgentResult, ModelAdapter, ModelRequest, ModelResponse, Session, SessionEvent,
    SessionId,
};

struct Offline;
impl ModelAdapter for Offline {
    fn name(&self) -> &str {
        "offline"
    }
    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        assert!(request.tools.is_empty());
        Ok(ModelResponse::text("Hello from an agent without tools."))
    }
}
fn main() -> AgentResult<()> {
    let agent = AgentLoop::without_tools(Box::new(Offline), 2);
    let mut session = Session::new(SessionId::generate());
    agent.run_turn(&mut session, "hello")?;
    for event in session.events() {
        if let SessionEvent::Assistant { text } = event {
            println!("{text}");
        }
    }
    Ok(())
}
