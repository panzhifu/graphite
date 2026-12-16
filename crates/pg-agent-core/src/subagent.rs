use crate::{
    error::{AgentError, AgentResult},
    loop_engine::{AgentLoop, TurnEndReason},
    session::{Session, SessionEvent, SessionId},
    tool::ToolContext,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubAgentKind {
    Task,
    Side,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubAgentRequest {
    pub prompt: String,
    pub kind: SubAgentKind,
    pub system_prompt: Option<String>,
    pub max_steps: usize,
}

impl SubAgentRequest {
    pub fn task(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            kind: SubAgentKind::Task,
            system_prompt: None,
            max_steps: 0,
        }
    }

    pub fn side(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            kind: SubAgentKind::Side,
            system_prompt: None,
            max_steps: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubAgentResult {
    pub session: Session,
    pub final_text: Option<String>,
    pub reason: TurnEndReason,
}

pub trait SubAgentSpawner {
    fn spawn(
        &self,
        request: SubAgentRequest,
        parent: &Session,
        ctx: &mut ToolContext<'_>,
    ) -> AgentResult<SubAgentResult>;
}

pub struct LocalSubAgentSpawner {
    loop_engine: AgentLoop,
    max_depth: u32,
}

impl LocalSubAgentSpawner {
    pub fn new(loop_engine: AgentLoop, max_depth: u32) -> Self {
        Self {
            loop_engine,
            max_depth,
        }
    }
}

impl SubAgentSpawner for LocalSubAgentSpawner {
    fn spawn(
        &self,
        request: SubAgentRequest,
        parent: &Session,
        ctx: &mut ToolContext<'_>,
    ) -> AgentResult<SubAgentResult> {
        self.run_child(request, parent, ctx, None)
    }
}
impl LocalSubAgentSpawner {
    pub fn spawn_stream(
        &self,
        request: SubAgentRequest,
        parent: &Session,
        ctx: &mut ToolContext<'_>,
        callback: &mut dyn FnMut(crate::AgentStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<SubAgentResult> {
        self.run_child(request, parent, ctx, Some(callback))
    }

    fn run_child(
        &self,
        request: SubAgentRequest,
        parent: &Session,
        ctx: &mut ToolContext<'_>,
        callback: Option<&mut dyn FnMut(crate::AgentStreamEvent) -> AgentResult<()>>,
    ) -> AgentResult<SubAgentResult> {
        let parent_depth = parent.header.delegation_depth;
        if parent_depth >= self.max_depth {
            return Err(AgentError::DelegationLimitExceeded(parent_depth as usize));
        }

        let child_id = SessionId::generate();
        let mut child = Session::with_parent(child_id, parent.id().clone(), parent_depth + 1);

        if let Some(system_prompt) = request.system_prompt {
            child.append(SessionEvent::System {
                text: system_prompt,
            });
        }

        // `max_steps` is a request-time cap; the current AgentLoop max is fixed at construction,
        // so respect it by rejecting requests that need more steps than the loop allows.
        if request.max_steps > 0 && request.max_steps < self.loop_engine.max_steps() {
            // Keep behavior predictable: callers can build a dedicated loop with the desired cap.
            return Err(AgentError::InvalidEvent(
                "subagent max_steps must be greater than or equal to loop max_steps".into(),
            ));
        }

        let reason = match callback {
            Some(callback) => {
                self.loop_engine
                    .run_turn_stream(&mut child, request.prompt, ctx, callback)?
            }
            None => self.loop_engine.run_turn(&mut child, request.prompt, ctx)?,
        };
        let final_text = child
            .events()
            .filter_map(|event| match event {
                SessionEvent::Assistant { text } => Some(text.clone()),
                _ => None,
            })
            .last();

        Ok(SubAgentResult {
            session: child,
            final_text,
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentStreamEvent, MockModelAdapter, ModelResponse, ToolRegistry,
        port::register_agent_principal, tool::ToolContext,
    };
    use pg_model::{ActorId, CommandEngine, Document, DocumentId};

    fn test_ctx(engine: &mut CommandEngine) -> (ToolContext<'_>, ActorId) {
        let actor = ActorId::from_u128(1);
        (ToolContext::new(engine, actor), actor)
    }

    fn engine_with_agent() -> (CommandEngine, ActorId) {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(1);
        register_agent_principal(&mut document, actor);
        (CommandEngine::new(document), actor)
    }

    #[test]
    fn spawns_subagent_with_parent_link() {
        let model = MockModelAdapter::new();
        model.push_response(ModelResponse::text("child done"));
        let loop_engine = AgentLoop::new(Box::new(model), ToolRegistry::new(), 4);
        let spawner = LocalSubAgentSpawner::new(loop_engine, 2);

        let parent = Session::new(SessionId::new("parent"));
        let (mut engine, _actor) = engine_with_agent();
        let (mut ctx, _actor) = test_ctx(&mut engine);
        let result = spawner
            .spawn(SubAgentRequest::task("do task"), &parent, &mut ctx)
            .unwrap();

        assert_eq!(
            result.session.header.parent_session,
            Some(parent.id().clone())
        );
        assert_eq!(result.session.header.delegation_depth, 1);
        assert_eq!(result.final_text.as_deref(), Some("child done"));
        assert_eq!(result.reason, TurnEndReason::Completed);
    }

    #[test]
    fn enforces_depth_limit() {
        let model = MockModelAdapter::new();
        let loop_engine = AgentLoop::new(Box::new(model), ToolRegistry::new(), 4);
        let spawner = LocalSubAgentSpawner::new(loop_engine, 1);

        let parent = Session::with_parent(SessionId::new("child"), SessionId::new("parent"), 1);
        let (mut engine, _actor) = engine_with_agent();
        let (mut ctx, _actor) = test_ctx(&mut engine);
        let result = spawner.spawn(SubAgentRequest::task("too deep"), &parent, &mut ctx);

        assert!(matches!(
            result,
            Err(AgentError::DelegationLimitExceeded(1))
        ));
    }

    #[test]
    fn subagent_stream_event_type_is_exported() {
        let event = AgentStreamEvent::TextDelta("hi".into());
        assert_eq!(event, AgentStreamEvent::TextDelta("hi".into()));
    }
}
