use crate::app_state::AppState;
use async_channel::Sender;
use pg_agent_core::{
    AgentError, AgentLoop, AgentResult, AgentStreamEvent, ApprovalResolver, CanvasPort,
    MockModelAdapter, ModelResponse, PermissionMode, PortError, Session, SessionEvent, SessionId,
    ToolContext, canvas_tool_registry,
};
use pg_model::{
    Action, ActorId, AttrValue, Conflict, Document, EngineError, Point2D, Principal, PrincipalKind,
    ResolvedCommand, Revision, Transaction,
};
use serde_json::{Value, json};
use std::sync::mpsc;

pub(super) enum Event {
    Stream(AgentStreamEvent),
    Ask(mpsc::Sender<bool>),
    Apply(Edit, mpsc::Sender<Result<(), PortError>>),
    Record(SessionEvent),
    Finished(AgentResult<()>),
}

pub(super) enum Edit {
    Submit(Transaction),
    Undo,
}

fn rejected(reason: &str) -> PortError {
    PortError::Rejected(EngineError::Document(Conflict::Invalid {
        reason: reason.into(),
    }))
}

fn agent_id() -> ActorId {
    static ACTOR: std::sync::LazyLock<ActorId> = std::sync::LazyLock::new(ActorId::new);
    *ACTOR
}

fn principal() -> Principal {
    let mut principal = Principal::new(agent_id(), PrincipalKind::Agent);
    principal
        .attributes
        .insert("role", AttrValue::Str("agent".into()));
    principal
}

struct CheckedQuery;

impl pg_agent_core::Tool for CheckedQuery {
    fn spec(&self) -> pg_agent_core::ToolSpec {
        pg_agent_core::QueryGraphTool.spec()
    }

    fn execute(&self, ctx: &mut ToolContext<'_>, args: &Value) -> AgentResult<String> {
        let doc = ctx.document();
        let default_actor = principal();
        let actor = doc
            .principals()
            .get(&agent_id().get().as_u128())
            .unwrap_or(&default_actor);
        if !doc
            .nodes()
            .iter()
            .all(|(key, _)| doc.can(actor, Action::Read, pg_model::NodeId::from_u128(*key)))
        {
            return Err(AgentError::ToolFailed {
                name: self.spec().name,
                message: "当前文档未授权 Agent 读取全部节点".into(),
            });
        }
        pg_agent_core::QueryGraphTool.execute(ctx, args)
    }
}

impl Edit {
    pub(super) fn apply(self, state: &mut AppState, version: u64) -> Result<(), PortError> {
        if state.document.change_count() != version {
            return Err(rejected("画布已更改，请重新发送指令"));
        }
        let Self::Submit(mut tx) = self else {
            return state
                .undo()
                .then_some(())
                .ok_or_else(|| rejected("无法撤销最近的操作"));
        };
        if tx.actor != agent_id() || tx.commands.iter().any(|cmd| cmd.actor != agent_id()) {
            return Err(rejected("Agent 身份不匹配"));
        }
        state.cancel_drag();
        let original = tx.commands.len();
        let mut last = tx
            .commands
            .last()
            .ok_or_else(|| rejected("空事务"))?
            .revision
            .lamport();
        pg_model::group::append_fit_commands(&state.document, &mut tx.commands);
        // ToolContext may already have reserved revisions for text or command IDs.
        for cmd in &mut tx.commands[original..] {
            last = last
                .checked_add(1)
                .ok_or_else(|| rejected("修订号超出范围"))?;
            cmd.revision = Revision::new(last, tx.actor);
        }
        for command in &tx.commands {
            let action = match command.payload {
                ResolvedCommand::AddNode { .. }
                | ResolvedCommand::AddEdge { .. }
                | ResolvedCommand::ConnectPorts { .. } => Action::Create,
                ResolvedCommand::RemoveNode { .. } | ResolvedCommand::RemoveEdge { .. } => {
                    Action::Delete
                }
                _ => Action::Write,
            };
            state
                .plugins
                .validate(agent_id(), action, &command.payload)
                .map_err(|e| PortError::Rejected(EngineError::Plugin(e)))?;
        }
        if !state
            .document
            .principals()
            .contains_key(&agent_id().get().as_u128())
        {
            state.document.register_principal(principal());
        }
        state
            .history
            .record_approved_agent(&mut state.document, state.actor, tx)
            .map_err(|e| PortError::Rejected(EngineError::Document(e)))?;
        state.transaction_recorded();
        Ok(())
    }
}

struct Approval(Sender<Event>);

impl ApprovalResolver for Approval {
    fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
        let (reply, rx) = mpsc::channel();
        self.0
            .send_blocking(Event::Ask(reply))
            .map_err(|_| PortError::Closed)?;
        Ok(rx.recv().unwrap_or(false))
    }
}

// The offline adapter issues exactly one call per turn. Never use its snapshot
// for a second edit after the host has advanced the document.
struct Port {
    snapshot: Document,
    events: Option<Sender<Event>>,
}

impl Port {
    fn apply(&mut self, edit: Edit) -> Result<(), PortError> {
        let (reply, rx) = mpsc::channel();
        self.events
            .take()
            .ok_or(PortError::Closed)?
            .send_blocking(Event::Apply(edit, reply))
            .map_err(|_| PortError::Closed)?;
        rx.recv().map_err(|_| PortError::Closed)?
    }
}

impl CanvasPort for Port {
    fn document(&self) -> &Document {
        &self.snapshot
    }
    fn next_revision(&mut self, actor: ActorId) -> Revision {
        self.snapshot.revision_for(actor)
    }
    fn submit(&mut self, tx: Transaction) -> Result<(), PortError> {
        self.apply(Edit::Submit(tx))
    }
    fn undo_last(&mut self) -> Result<(), PortError> {
        self.apply(Edit::Undo)
    }
}

fn response(input: &str, center: Point2D) -> AgentResult<ModelResponse> {
    let (name, args) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    let args = args.trim();
    let response = match name {
        "查询" | "查询画布" | "query" => {
            ModelResponse::tool_call("canvas.query_graph", json!({}))
        }
        "撤销" | "undo" if args.is_empty() => ModelResponse::tool_call("canvas.undo", json!({})),
        "新建" | "create" => ModelResponse::tool_call(
            "canvas.create_node",
            json!({
                "x":center.x.to_f64()-90., "y":center.y.to_f64()-55., "text":args
            }),
        ),
        name if name.starts_with("canvas.") => {
            if !canvas_tool_registry().contains(name) {
                return Err(AgentError::UnknownTool(name.into()));
            }
            ModelResponse::tool_call(
                name,
                if args.is_empty() {
                    json!({})
                } else {
                    serde_json::from_str(args)?
                },
            )
        }
        _ => ModelResponse::text(
            "离线指令可用「查询」「新建 文字」「撤销」，或输入 canvas.工具名 和 JSON 参数。",
        ),
    };
    Ok(response)
}

pub(super) fn run(
    input: String,
    snapshot: Document,
    center: Point2D,
    events: &Sender<Event>,
) -> AgentResult<()> {
    let model = MockModelAdapter::new();
    model.push_response(response(&input, center)?);
    model.push_response(ModelResponse {
        actions: vec![],
        usage: None,
    });
    let mut tools = canvas_tool_registry();
    tools.register(CheckedQuery);
    let agent = AgentLoop::new(Box::new(model), tools, 2)
        .with_permission(PermissionMode::Default)
        .with_approval(Box::new(Approval(events.clone())));
    let mut port = Port {
        snapshot,
        events: Some(events.clone()),
    };
    let mut session = Session::new(SessionId::generate());
    let result = agent.run_turn_stream(
        &mut session,
        input,
        &mut ToolContext::new(&mut port, agent_id()),
        &mut |event| {
            events
                .send_blocking(Event::Stream(event))
                .map_err(|_| PortError::Closed.into())
        },
    );
    for event in session.events() {
        if matches!(
            event,
            SessionEvent::Assistant { .. } | SessionEvent::ToolResult { .. }
        ) {
            events
                .send_blocking(Event::Record(event.clone()))
                .map_err(|_| PortError::Closed)?;
        }
    }
    result.map(|_| ())
}
#[cfg(test)]
mod tests;
