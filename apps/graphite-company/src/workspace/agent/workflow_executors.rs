//! Host-provided workflow node executors.
//!
//! These executors need services owned by `graphite-company` (model provider, tool
//! registry, canvas event channel). They are registered into the generic
//! `pg_workflow::NodeExecutorRegistry` only when the `workflow` feature is on.

use super::approval::{Approval, Origin};
use super::runtime::{self, Event, Port};
use async_channel::{Sender, WeakSender};
use pg_agent_canvas_host::{CanvasContext, CanvasToolkit};
use pg_agent_core::{
    AgentStreamEvent, ApprovalResolver, CancellationToken, Message, ModelAdapter, ModelRequest,
};
use pg_model::{AttrValue, Attributes, Document, NodeId};
use pg_workflow::{
    ExecutionBudget, ExecutionRequest, NodeExecutionContext, NodeExecutor, NodeExecutorRegistry,
    NodeOutcome, WORKFLOW_ARGUMENTS_KEY, WORKFLOW_ENTRY_KEY, WORKFLOW_LLM_STEP_KIND,
    WORKFLOW_MAX_DEPTH_KEY, WORKFLOW_OUTPUT_KEY, WORKFLOW_PROMPT_KEY, WORKFLOW_SUBGRAPH_KIND,
    WORKFLOW_TOOL_KIND, WORKFLOW_TOOL_NAME_KEY, WorkflowCancellation, WorkflowError, WorkflowHost,
    WorkflowRuntime,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub(super) struct WorkflowServices {
    document: Option<Document>,
    // The panel outlives a worker. Do not keep its channel open on failure.
    events: Option<WeakSender<Event>>,
    model: Option<Arc<dyn ModelAdapter>>,
    tools: Option<Arc<CanvasToolkit>>,
    cancel: Option<CancellationToken>,
    approval_required: bool,
}

impl Default for WorkflowServices {
    fn default() -> Self {
        Self {
            document: None,
            events: None,
            model: None,
            tools: None,
            cancel: None,
            approval_required: true,
        }
    }
}

impl WorkflowServices {
    // Each workflow tool opens a new port. Its snapshot must include previous
    // writes accepted by this turn, including those from the parent agent.
    pub(super) fn refresh_document(&mut self, token: &CancellationToken, document: &Document) {
        if self.cancel.as_ref() == Some(token)
            && !token.is_cancelled()
            && let Some(snapshot) = &mut self.document
            && snapshot.id == document.id
        {
            snapshot.clone_from(document);
        }
    }

    pub(super) fn configure(
        &mut self,
        document: Document,
        events: Sender<Event>,
        model: Option<Arc<dyn ModelAdapter>>,
        tools: Arc<CanvasToolkit>,
        cancel: CancellationToken,
    ) {
        self.document = Some(document);
        self.events = Some(events.downgrade());
        self.model = model;
        self.tools = Some(tools);
        self.cancel = Some(cancel);
        self.approval_required = true;
    }
}

pub(super) fn configure_services(
    services: &Arc<Mutex<WorkflowServices>>,
    document: Document,
    events: Sender<Event>,
    model: Option<Arc<dyn ModelAdapter>>,
    tools: Arc<CanvasToolkit>,
    cancel: CancellationToken,
) {
    if let Ok(mut guard) = services.lock() {
        guard.configure(document, events, model, tools, cancel);
    }
}

pub(super) fn create_workflow_host()
-> Result<(Arc<WorkflowHost>, Arc<Mutex<WorkflowServices>>), WorkflowError> {
    let services = Arc::new(Mutex::new(WorkflowServices::default()));
    let runtime = build_runtime(services.clone(), 0)?;
    Ok((Arc::new(WorkflowHost::new(runtime)), services))
}

fn build_runtime(
    services: Arc<Mutex<WorkflowServices>>,
    depth: usize,
) -> Result<WorkflowRuntime, WorkflowError> {
    let mut registry = NodeExecutorRegistry::with_builtins();
    registry.register(Box::new(LlmStepExecutor {
        services: services.clone(),
    }))?;
    registry.register(Box::new(ToolExecutor {
        services: services.clone(),
    }))?;
    registry.register(Box::new(SubgraphExecutor { services, depth }))?;
    Ok(WorkflowRuntime::with_executors(registry))
}

struct LlmStepExecutor {
    services: Arc<Mutex<WorkflowServices>>,
}

impl NodeExecutor for LlmStepExecutor {
    fn id(&self) -> &str {
        "workflow.llm_step"
    }

    fn kinds(&self) -> Vec<pg_model::KindId> {
        vec![pg_model::KindId::from_u128(WORKFLOW_LLM_STEP_KIND)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        let (model, cancel) = {
            let guard = self.services.lock().map_err(|_| lock_error())?;
            (
                guard.model.clone(),
                guard.cancel.clone().unwrap_or_default(),
            )
        };
        let Some(model) = model else {
            return Ok(NodeOutcome::Fail {
                code: "MODEL_NOT_CONFIGURED".into(),
                message: "workflow.llm_step requires an online model provider".into(),
            });
        };
        if cancel.is_cancelled() {
            return Ok(NodeOutcome::Fail {
                code: "CANCELLED".into(),
                message: "workflow was cancelled".into(),
            });
        }

        let prompt = attr_str(&ctx.node.attributes, WORKFLOW_PROMPT_KEY)
            .unwrap_or_else(|| "根据工作流状态生成结果。".into());
        let request = ModelRequest {
            messages: vec![
                Message::System {
                    text: "你是 Graphite 工作流节点执行器。按用户要求处理输入并返回简洁结果。"
                        .into(),
                },
                Message::User {
                    text: format!("{prompt}\n\nWorkflow state:\n{}", ctx.state),
                },
            ],
            tools: Vec::new(),
        };
        let response = model
            .complete_stream_with_cancel(&request, &mut |_| Ok(()), &cancel)
            .map_err(|error| WorkflowError::NodeFailed {
                node: ctx.node.id,
                code: "MODEL_ERROR".into(),
                message: error.to_string(),
            })?;
        let output = response
            .actions
            .into_iter()
            .find_map(|action| match action {
                pg_agent_core::ModelAction::Text(text) => Some(Value::String(text)),
                _ => None,
            })
            .unwrap_or_else(|| Value::Null);
        store_output(ctx, output.clone());
        Ok(forward(ctx, output))
    }
}

struct ToolExecutor {
    services: Arc<Mutex<WorkflowServices>>,
}

impl NodeExecutor for ToolExecutor {
    fn id(&self) -> &str {
        "workflow.tool"
    }

    fn kinds(&self) -> Vec<pg_model::KindId> {
        vec![pg_model::KindId::from_u128(WORKFLOW_TOOL_KIND)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        let Some(tool_name) = attr_str(&ctx.node.attributes, WORKFLOW_TOOL_NAME_KEY) else {
            return Ok(NodeOutcome::Fail {
                code: "TOOL_MISSING".into(),
                message: "workflow.tool requires graphite.workflow.tool".into(),
            });
        };
        let (document, events, tools, cancel, approval_required) = {
            let guard = self.services.lock().map_err(|_| lock_error())?;
            (
                guard.document.clone(),
                guard.events.as_ref().and_then(WeakSender::upgrade),
                guard.tools.clone(),
                guard.cancel.clone().unwrap_or_default(),
                guard.approval_required,
            )
        };
        let (Some(document), Some(events), Some(tools)) = (document, events, tools) else {
            return Ok(NodeOutcome::Fail {
                code: "HOST_NOT_CONFIGURED".into(),
                message: "workflow.tool requires host services".into(),
            });
        };
        if cancel.is_cancelled() {
            return Ok(NodeOutcome::Fail {
                code: "CANCELLED".into(),
                message: "workflow was cancelled".into(),
            });
        }

        let arguments =
            attr_json(&ctx.node.attributes, WORKFLOW_ARGUMENTS_KEY).unwrap_or_else(|| json!({}));
        if approval_required {
            let approval = Approval {
                origin: Origin::Workflow(ctx.run_id),
                events: events.clone(),
                cancel: cancel.clone(),
            };
            match approval.approve(&tool_name, &arguments) {
                Ok(true) => {}
                Ok(false) => {
                    return Ok(NodeOutcome::Fail {
                        code: "PERMISSION_DENIED".into(),
                        message: format!("tool {tool_name} was not approved"),
                    });
                }
                Err(_) => {
                    return Ok(NodeOutcome::Fail {
                        code: "CANCELLED".into(),
                        message: "workflow approval channel closed".into(),
                    });
                }
            }
        }

        let port = Port::new(document, events, cancel);
        let mut tool_ctx = CanvasContext::new(
            port,
            runtime::agent_id(),
            pg_agent_canvas_host::CallSource::Workflow,
        );
        let output = match tools.execute(&tool_name, &mut tool_ctx, &arguments) {
            Ok(output) => Value::String(output),
            Err(error) => {
                return Ok(NodeOutcome::Fail {
                    code: "TOOL_FAILED".into(),
                    message: error.to_string(),
                });
            }
        };
        store_output(ctx, output.clone());
        Ok(forward(ctx, output))
    }
}

struct SubgraphExecutor {
    services: Arc<Mutex<WorkflowServices>>,
    depth: usize,
}

impl NodeExecutor for SubgraphExecutor {
    fn id(&self) -> &str {
        "workflow.subgraph"
    }

    fn kinds(&self) -> Vec<pg_model::KindId> {
        vec![pg_model::KindId::from_u128(WORKFLOW_SUBGRAPH_KIND)]
    }

    fn execute(&self, ctx: &mut NodeExecutionContext<'_>) -> Result<NodeOutcome, WorkflowError> {
        let (document, events, cancel) = {
            let guard = self.services.lock().map_err(|_| lock_error())?;
            (
                guard.document.clone(),
                guard.events.as_ref().and_then(WeakSender::upgrade),
                guard.cancel.clone().unwrap_or_default(),
            )
        };
        let Some(document) = document else {
            return Ok(NodeOutcome::Fail {
                code: "HOST_NOT_CONFIGURED".into(),
                message: "workflow.subgraph requires a document snapshot".into(),
            });
        };
        let max_depth = attr_int(&ctx.node.attributes, WORKFLOW_MAX_DEPTH_KEY)
            .unwrap_or(4)
            .max(1) as usize;
        if self.depth >= max_depth {
            return Ok(NodeOutcome::Fail {
                code: "SUBGRAPH_DEPTH_EXCEEDED".into(),
                message: format!(
                    "subgraph depth {} exceeds limit {max_depth}",
                    self.depth + 1
                ),
            });
        }
        let entry = subgraph_entry(ctx)?;
        if cancel.is_cancelled() {
            return Ok(NodeOutcome::Fail {
                code: "CANCELLED".into(),
                message: "workflow was cancelled".into(),
            });
        }

        let runtime = build_runtime(self.services.clone(), self.depth + 1)?;
        let mut session = match runtime.start(
            &document,
            ExecutionRequest {
                entry,
                initial_state: ctx.state.clone(),
                budget: ExecutionBudget::default(),
            },
        ) {
            Ok(session) => session,
            Err(error) => {
                return Ok(NodeOutcome::Fail {
                    code: "SUBGRAPH_START_FAILED".into(),
                    message: error.to_string(),
                });
            }
        };
        let wf_cancel = WorkflowCancellation::default();
        if cancel.is_cancelled() {
            wf_cancel.cancel();
        }
        let outcome = runtime.run_to_completion_with_cancel(&mut session, &wf_cancel);
        if let Some(events) = events {
            for event in &session.run.events {
                if let Ok(value) = serde_json::to_value(event) {
                    let _ = events.send_blocking(Event::Stream(AgentStreamEvent::WorkflowEvent {
                        run_id: session.run.id.to_string(),
                        event: value,
                    }));
                }
            }
        }
        match outcome {
            Ok(_) | Err(WorkflowError::Cancelled { .. }) if cancel.is_cancelled() => {
                return Ok(NodeOutcome::Fail {
                    code: "CANCELLED".into(),
                    message: "workflow was cancelled".into(),
                });
            }
            Ok(_) => {}
            Err(error) => {
                return Ok(NodeOutcome::Fail {
                    code: "SUBGRAPH_FAILED".into(),
                    message: error.to_string(),
                });
            }
        }

        let output = session.run.state.clone();
        for (key, value) in session.run.variables {
            ctx.variables.insert(key, value);
        }
        if let (Value::Object(parent), Value::Object(child)) = (&mut *ctx.state, &output) {
            for (key, value) in child {
                parent.insert(key.clone(), value.clone());
            }
        }
        store_output(ctx, output.clone());
        Ok(forward(ctx, output))
    }
}

fn subgraph_entry(ctx: &NodeExecutionContext<'_>) -> Result<NodeId, WorkflowError> {
    if let Some(raw) = attr_str(&ctx.node.attributes, WORKFLOW_ENTRY_KEY) {
        return NodeId::parse(&raw).map_err(|_| WorkflowError::InvalidRequest {
            reason: format!("invalid subgraph entry node id: {raw}"),
        });
    }
    ctx.node
        .children
        .first()
        .copied()
        .ok_or_else(|| WorkflowError::InvalidRequest {
            reason: "subgraph node has no entry attribute or child".into(),
        })
}

fn attr_int(attributes: &Attributes, key: &str) -> Option<i64> {
    attributes.get(key).and_then(AttrValue::as_int)
}

fn attr_str(attributes: &Attributes, key: &str) -> Option<String> {
    attributes
        .get(key)
        .and_then(AttrValue::as_str)
        .map(str::to_string)
}

fn attr_json(attributes: &Attributes, key: &str) -> Option<Value> {
    let raw = attr_str(attributes, key)?;
    serde_json::from_str(&raw).ok()
}

fn store_output(ctx: &mut NodeExecutionContext<'_>, output: Value) {
    if let Some(key) = attr_str(&ctx.node.attributes, WORKFLOW_OUTPUT_KEY) {
        ctx.variables.insert(key.clone(), output.clone());
        if let Value::Object(map) = &mut *ctx.state {
            map.insert(key, output);
        }
    }
}

fn forward(ctx: &NodeExecutionContext<'_>, output: Value) -> NodeOutcome {
    let next = ctx
        .node
        .outgoing
        .iter()
        .filter(|edge| !edge.hidden)
        .map(|edge| edge.target)
        .collect::<Vec<_>>();
    if next.is_empty() {
        NodeOutcome::Finish { output }
    } else {
        NodeOutcome::Continue { output, next }
    }
}

fn lock_error() -> WorkflowError {
    WorkflowError::InvalidRequest {
        reason: "workflow services lock poisoned".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_canvas_host::CanvasContext;
    use pg_agent_core::{MockModelAdapter, ModelResponse, ToolSpec};
    use pg_model::{
        Action, ActorId, AttrValue, Command, Decision, DocumentId, EdgeId, EventId, KindId, NodeId,
        Policy, Principal, PrincipalKind, ResolvedCommand, Transaction, TransactionId, Transform2D,
    };
    use pg_tool_runtime::{Tool, ToolCall};
    use pg_workflow::{
        WORKFLOW_END_KIND, WORKFLOW_ENTRY_KEY, WORKFLOW_INFO_KIND, WORKFLOW_MAX_DEPTH_KEY,
        WORKFLOW_OUTPUT_KEY, WORKFLOW_PROMPT_KEY, WORKFLOW_START_KIND, WORKFLOW_SUBGRAPH_KIND,
        WORKFLOW_TOOL_NAME_KEY, WorkflowNode,
    };
    use serde_json::json;

    fn node(id: u128, kind: u128, attributes: Attributes) -> WorkflowNode {
        WorkflowNode {
            id: NodeId::from_u128(id),
            kind: pg_model::KindId::from_u128(kind),
            parent: None,
            children: Vec::new(),
            attributes,
            hidden: false,
            locked: false,
            outgoing: Vec::new(),
        }
    }

    #[test]
    fn llm_step_executor_uses_model_and_writes_output() {
        let model = MockModelAdapter::new();
        model.push_response(ModelResponse::text("generated"));
        let services = Arc::new(Mutex::new(WorkflowServices {
            model: Some(Arc::new(model)),
            ..WorkflowServices::default()
        }));
        let mut attrs = Attributes::new();
        attrs.insert(WORKFLOW_PROMPT_KEY, AttrValue::Str("写一句摘要".into()));
        attrs.insert(WORKFLOW_OUTPUT_KEY, AttrValue::Str("draft".into()));
        let node = node(1, WORKFLOW_LLM_STEP_KIND, attrs);
        let mut state = json!({});
        let mut variables = std::collections::BTreeMap::new();
        let mut ctx = NodeExecutionContext {
            run_id: pg_workflow::RunId::new(),
            node: &node,
            state: &mut state,
            variables: &mut variables,
        };
        let outcome = LlmStepExecutor { services }.execute(&mut ctx).unwrap();
        assert!(matches!(outcome, NodeOutcome::Finish { .. }));
        assert_eq!(state["draft"], json!("generated"));
        assert_eq!(variables.get("draft"), Some(&json!("generated")));
    }

    #[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
    #[serde(transparent)]
    struct EchoArgs(std::collections::BTreeMap<String, Value>);

    struct EchoTool;

    impl pg_tool_runtime::Tool<CanvasContext> for EchoTool {
        type Args = EchoArgs;
        type Output = String;

        fn name(&self) -> &str {
            "echo"
        }

        fn description(&self, _ctx: &pg_tool_runtime::ListToolsContext) -> String {
            "echo args".into()
        }

        fn risk(&self) -> pg_agent_core::ToolRisk {
            pg_agent_core::ToolRisk::ReadOnly
        }

        fn execute(
            &self,
            _ctx: &mut CanvasContext,
            _call: &ToolCall<'_>,
            args: EchoArgs,
        ) -> pg_agent_core::AgentResult<String> {
            Ok(Value::Object(args.0.into_iter().collect()).to_string())
        }
    }

    #[test]
    fn only_current_turn_edits_advance_the_next_workflow_snapshot() {
        let mut state = crate::app_state::tests::test_state();
        let (events, rx) = async_channel::bounded(4);
        let token = CancellationToken::default();
        let mut services = WorkflowServices::default();
        let initial = state.engine.document().clone();
        services.configure(
            initial.clone(),
            events.clone(),
            None,
            Arc::new(CanvasToolkit::new()),
            token.clone(),
        );
        for _ in 0..2 {
            state.create_kind_at(
                KindId::from_u128(crate::node_registry::IMAGE),
                pg_model::Point2D::ORIGIN,
            );
            let next = state.engine.document();
            let previous = services.document.clone().unwrap();
            assert_ne!(previous.change_count(), next.change_count());
            services.refresh_document(&CancellationToken::default(), next);
            assert_eq!(services.document.as_ref(), Some(&previous));
            services.refresh_document(&token, next);
            assert_eq!(services.document.as_ref(), Some(next));
        }
        token.cancel();
        services.refresh_document(&token, &initial);
        assert_eq!(services.document.as_ref(), Some(state.engine.document()));
        drop(events);
        assert!(
            rx.is_closed(),
            "idle services must not keep a failed worker alive"
        );
    }

    #[test]
    fn workflow_approval_names_the_run_and_denial_stops_the_tool() {
        let (events, rx) = async_channel::bounded(4);
        let mut tools = CanvasToolkit::new();
        tools.register(EchoTool);
        let services = Arc::new(Mutex::new(WorkflowServices {
            document: Some(Document::new(DocumentId::new())),
            events: Some(events.downgrade()),
            tools: Some(Arc::new(tools)),
            ..WorkflowServices::default()
        }));
        let run_id = pg_workflow::RunId::new();
        let worker = std::thread::spawn(move || {
            let mut attrs = Attributes::new();
            attrs.insert(WORKFLOW_TOOL_NAME_KEY, AttrValue::Str("echo".into()));
            attrs.insert(
                WORKFLOW_ARGUMENTS_KEY,
                AttrValue::Str(json!({"text":"主 Agent"}).to_string()),
            );
            let node = node(2, WORKFLOW_TOOL_KIND, attrs);
            let mut ctx = NodeExecutionContext {
                run_id,
                node: &node,
                state: &mut json!({}),
                variables: &mut std::collections::BTreeMap::new(),
            };
            ToolExecutor { services }.execute(&mut ctx).unwrap()
        });
        let Event::Ask(request) = rx.recv_blocking().unwrap() else {
            panic!("expected approval")
        };
        assert_eq!(request.origin, Origin::Workflow(run_id));
        assert_eq!(request.tool, "echo");
        assert_eq!(request.arguments, json!({"text":"主 Agent"}));
        assert_eq!(request.respond(false), Some(false));
        assert!(
            matches!(worker.join().unwrap(), NodeOutcome::Fail { code, .. } if code == "PERMISSION_DENIED")
        );
    }

    #[test]
    fn tool_executor_runs_registered_tool_without_approval() {
        let mut tools = CanvasToolkit::new().with_authorizer(|caller, spec, _| {
            caller.source == pg_agent_canvas_host::CallSource::Workflow && spec.name == "echo"
        });
        tools.register(EchoTool);
        let (events, _rx) = async_channel::bounded(4);
        let services = Arc::new(Mutex::new(WorkflowServices {
            document: Some(Document::new(pg_model::DocumentId::new())),
            events: Some(events.downgrade()),
            tools: Some(Arc::new(tools)),
            approval_required: false,
            ..WorkflowServices::default()
        }));
        let mut attrs = Attributes::new();
        attrs.insert(WORKFLOW_TOOL_NAME_KEY, AttrValue::Str("echo".into()));
        attrs.insert(WORKFLOW_OUTPUT_KEY, AttrValue::Str("tool_out".into()));
        let node = node(2, WORKFLOW_TOOL_KIND, attrs);
        let mut state = json!({});
        let mut variables = std::collections::BTreeMap::new();
        let mut ctx = NodeExecutionContext {
            run_id: pg_workflow::RunId::new(),
            node: &node,
            state: &mut state,
            variables: &mut variables,
        };
        let outcome = ToolExecutor { services }.execute(&mut ctx).unwrap();
        assert!(matches!(outcome, NodeOutcome::Finish { .. }));
        assert_eq!(state["tool_out"], json!("{}"));
    }

    #[test]
    fn llm_step_fails_without_model() {
        let services = Arc::new(Mutex::new(WorkflowServices::default()));
        let node = node(3, WORKFLOW_LLM_STEP_KIND, Attributes::new());
        let mut state = json!({});
        let mut variables = std::collections::BTreeMap::new();
        let mut ctx = NodeExecutionContext {
            run_id: pg_workflow::RunId::new(),
            node: &node,
            state: &mut state,
            variables: &mut variables,
        };
        let outcome = LlmStepExecutor { services }.execute(&mut ctx).unwrap();
        assert!(
            matches!(outcome, NodeOutcome::Fail { code, .. } if code == "MODEL_NOT_CONFIGURED")
        );
    }

    fn document_with_workflow() -> Document {
        let actor = ActorId::from_u128(1);
        let mut document = Document::new(DocumentId::from_u128(900));
        let mut principal = Principal::new(actor, PrincipalKind::Agent);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write],
        });
        let tx = TransactionId::new();
        let specs = [
            (1u128, WORKFLOW_START_KIND),
            (2, WORKFLOW_INFO_KIND),
            (3, WORKFLOW_END_KIND),
        ];
        let mut commands = Vec::new();
        for (id, kind) in specs {
            commands.push(Command::new(
                EventId::new(),
                tx,
                actor,
                document.revision_for(actor),
                Vec::new(),
                ResolvedCommand::AddNode {
                    id: NodeId::from_u128(id),
                    kind: KindId::from_u128(kind),
                    parent: None,
                    position: 0,
                    transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
                },
            ));
        }
        for (id, source, target) in [(10u128, 1u128, 2u128), (11, 2, 3)] {
            commands.push(Command::new(
                EventId::new(),
                tx,
                actor,
                document.revision_for(actor),
                Vec::new(),
                ResolvedCommand::AddEdge {
                    id: EdgeId::from_u128(id),
                    kind: KindId::from_u128(1),
                    source: NodeId::from_u128(source),
                    target: NodeId::from_u128(target),
                },
            ));
        }
        document
            .commit(Transaction::new(tx, actor, commands))
            .expect("workflow document commits");
        document
    }

    #[test]
    fn subgraph_executor_runs_child_plan_and_merges_output() {
        let (events, _rx) = async_channel::bounded(16);
        let services = Arc::new(Mutex::new(WorkflowServices {
            document: Some(document_with_workflow()),
            events: Some(events.downgrade()),
            approval_required: false,
            ..WorkflowServices::default()
        }));
        let mut attrs = Attributes::new();
        attrs.insert(
            WORKFLOW_ENTRY_KEY,
            AttrValue::Str(NodeId::from_u128(1).to_string()),
        );
        attrs.insert(WORKFLOW_OUTPUT_KEY, AttrValue::Str("sub_out".into()));
        let mut node = node(9, WORKFLOW_SUBGRAPH_KIND, attrs);
        node.children.push(NodeId::from_u128(1));
        let mut state = json!({"seed": "x"});
        let mut variables = std::collections::BTreeMap::new();
        let mut ctx = NodeExecutionContext {
            run_id: pg_workflow::RunId::new(),
            node: &node,
            state: &mut state,
            variables: &mut variables,
        };
        let outcome = SubgraphExecutor { services, depth: 0 }
            .execute(&mut ctx)
            .unwrap();
        assert!(matches!(outcome, NodeOutcome::Finish { .. }));
        assert_eq!(state["seed"], json!("x"));
        assert!(state.get("sub_out").is_some());
    }

    #[test]
    fn subgraph_executor_enforces_depth_limit() {
        let services = Arc::new(Mutex::new(WorkflowServices {
            document: Some(document_with_workflow()),
            ..WorkflowServices::default()
        }));
        let mut attrs = Attributes::new();
        attrs.insert(
            WORKFLOW_ENTRY_KEY,
            AttrValue::Str(NodeId::from_u128(1).to_string()),
        );
        attrs.insert(WORKFLOW_MAX_DEPTH_KEY, AttrValue::Int(2));
        let node = node(9, WORKFLOW_SUBGRAPH_KIND, attrs);
        let mut state = json!({});
        let mut variables = std::collections::BTreeMap::new();
        let mut ctx = NodeExecutionContext {
            run_id: pg_workflow::RunId::new(),
            node: &node,
            state: &mut state,
            variables: &mut variables,
        };
        let outcome = SubgraphExecutor { services, depth: 2 }
            .execute(&mut ctx)
            .unwrap();
        assert!(
            matches!(outcome, NodeOutcome::Fail { code, .. } if code == "SUBGRAPH_DEPTH_EXCEEDED")
        );
    }

    #[test]
    fn subgraph_executor_requires_entry_or_child() {
        let services = Arc::new(Mutex::new(WorkflowServices {
            document: Some(document_with_workflow()),
            ..WorkflowServices::default()
        }));
        let node = node(9, WORKFLOW_SUBGRAPH_KIND, Attributes::new());
        let mut state = json!({});
        let mut variables = std::collections::BTreeMap::new();
        let mut ctx = NodeExecutionContext {
            run_id: pg_workflow::RunId::new(),
            node: &node,
            state: &mut state,
            variables: &mut variables,
        };
        let error = SubgraphExecutor { services, depth: 0 }
            .execute(&mut ctx)
            .unwrap_err();
        assert!(matches!(error, WorkflowError::InvalidRequest { .. }));
    }
}
