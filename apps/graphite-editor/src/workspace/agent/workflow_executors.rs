//! Host-provided workflow node executors.
//!
//! These executors need services owned by `pg-app` (model provider, tool
//! registry, canvas event channel). They are registered into the generic
//! `pg_workflow::NodeExecutorRegistry` only when the `workflow` feature is on.

use super::runtime::{self, Event, Port};
use pg_agent_canvas_host::{CallSource, Caller, CanvasContext, OperationStatus, move_request};
use pg_agent_core::{AgentStreamEvent, Message, ModelAdapter, ModelRequest};
use pg_model::{AttrValue, Attributes, MOVE_NODE, NodeId, OperationId};
use pg_workflow::{
    ExecutionBudget, ExecutionRequest, NodeExecutionContext, NodeExecutor, NodeExecutorRegistry,
    NodeOutcome, WORKFLOW_ARGUMENTS_KEY, WORKFLOW_ENTRY_KEY, WORKFLOW_LLM_STEP_KIND,
    WORKFLOW_MAX_DEPTH_KEY, WORKFLOW_OUTPUT_KEY, WORKFLOW_PROMPT_KEY, WORKFLOW_SUBGRAPH_KIND,
    WORKFLOW_TOOL_KIND, WORKFLOW_TOOL_NAME_KEY, WorkflowCancellation, WorkflowError, WorkflowHost,
    WorkflowRuntime,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

#[derive(Default)]
pub(super) struct WorkflowServices {
    run: Weak<runtime::Run>,
    model: Option<Arc<dyn ModelAdapter>>,
    moves: HashMap<(pg_workflow::RunId, NodeId), OperationId>,
}

pub(super) fn configure_services(
    services: &Arc<Mutex<WorkflowServices>>,
    run: &Arc<runtime::Run>,
    model: Option<Arc<dyn ModelAdapter>>,
) -> pg_agent_core::AgentResult<()> {
    let mut guard = services
        .lock()
        .map_err(|_| pg_agent_core::AgentError::Cancelled)?;
    guard.run = Arc::downgrade(run);
    guard.model = model;
    Ok(())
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
                guard
                    .run
                    .upgrade()
                    .map(|run| run.cancel.clone())
                    .unwrap_or_default(),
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
            .map_err(|_| WorkflowError::NodeFailed {
                node: ctx.node.id,
                code: "MODEL_ERROR".into(),
                message: "工作流执行失败".into(),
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
        let (run, operation) = {
            let mut guard = self.services.lock().map_err(|_| lock_error())?;
            let Some(run) = guard.run.upgrade().filter(|run| run.live()) else {
                return Ok(denied());
            };
            let operation = (tool_name == MOVE_NODE).then(|| {
                *guard
                    .moves
                    .entry((ctx.run_id, ctx.node.id))
                    .or_insert_with(OperationId::new)
            });
            (run, operation)
        };
        let arguments = match attr_str(&ctx.node.attributes, WORKFLOW_ARGUMENTS_KEY) {
            Some(raw) => match serde_json::from_str(&raw) {
                Ok(value) => value,
                Err(_) => return Ok(denied()),
            },
            None => json!({}),
        };
        let actor = runtime::workflow_id();
        let caller = Caller {
            actor,
            source: CallSource::Workflow,
            document_id: run.document,
        };
        let tools = run.tools.registry();
        if !tools.allows(caller, &tool_name, &arguments) {
            return Ok(denied());
        }
        let Ok(mut port) = Port::new(run.clone(), CallSource::Workflow) else {
            return Ok(denied());
        };
        if run
            .events
            .send_blocking(Event::Stream(AgentStreamEvent::ToolCall {
                name: tool_name.clone(),
                arguments: arguments.clone(),
            }))
            .is_err()
        {
            return Ok(denied());
        }
        let output = if let Some(id) = operation {
            let Ok(request) = move_request(id, &arguments) else {
                return Ok(denied());
            };
            match tools.move_node(&mut port, actor, CallSource::Workflow, request, &run.cancel) {
                Ok(OperationStatus::Committed(Some(receipt))) => {
                    json!({"version":receipt.version,"change_id":receipt.change_id})
                }
                Ok(OperationStatus::Committed(None)) => json!({"unchanged":true}),
                Ok(OperationStatus::Unknown { .. } | OperationStatus::InProgress) => {
                    return Ok(NodeOutcome::Fail {
                        code: "COMMIT_UNCERTAIN".into(),
                        message: "提交状态待核实".into(),
                    });
                }
                _ => return Ok(denied()),
            }
        } else {
            if (tools.risk(&tool_name) != Some(pg_agent_core::ToolRisk::ReadOnly)
                || run.mode == pg_agent_core::PermissionMode::Default)
                && run.ask().is_none()
            {
                return Ok(denied());
            }
            let mut tool_ctx = CanvasContext::new(port, actor, CallSource::Workflow);
            let Ok(result) = tools.execute(&tool_name, &mut tool_ctx, &arguments) else {
                return Ok(denied());
            };
            Value::String(result)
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
        let Some(run) = self
            .services
            .lock()
            .map_err(|_| lock_error())?
            .run
            .upgrade()
            .filter(|run| run.live())
        else {
            return Ok(denied());
        };
        let document = run.snapshot.lock().map_err(|_| lock_error())?.clone();
        let cancel = &run.cancel;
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
            Err(_) => {
                return Ok(NodeOutcome::Fail {
                    code: "SUBGRAPH_START_FAILED".into(),
                    message: "工作流执行失败".into(),
                });
            }
        };
        let wf_cancel = WorkflowCancellation::default();
        if cancel.is_cancelled() {
            wf_cancel.cancel();
        }
        let outcome = runtime.run_to_completion_with_cancel(&mut session, &wf_cancel);
        if run.live() {
            for event in &session.run.events {
                if let Ok(value) = serde_json::to_value(event) {
                    let _ =
                        run.events
                            .send_blocking(Event::Stream(AgentStreamEvent::WorkflowEvent {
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
            Err(_) => {
                return Ok(NodeOutcome::Fail {
                    code: "SUBGRAPH_FAILED".into(),
                    message: "工作流执行失败".into(),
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
            reason: "invalid subgraph entry node id".into(),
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

fn denied() -> NodeOutcome {
    NodeOutcome::Fail {
        code: "PERMISSION_DENIED".into(),
        message: "工作流调用被拒绝".into(),
    }
}

fn attr_str(attributes: &Attributes, key: &str) -> Option<String> {
    attributes
        .get(key)
        .and_then(AttrValue::as_str)
        .map(str::to_string)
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
    use pg_agent_canvas_host::{CanvasContext, CanvasToolkit};
    use pg_model::Document;
    use pg_tool_runtime::{Tool, ToolCall};

    fn fixture(
        document: Document,
        tools: Option<CanvasToolkit>,
    ) -> (
        Arc<runtime::Run>,
        async_channel::Receiver<Event>,
        Arc<Mutex<WorkflowServices>>,
    ) {
        let (events, rx) = async_channel::unbounded();
        let run = Arc::new(runtime::Run {
            tools: Arc::new(runtime::AgentTools::fixture(tools)),
            document: document.id,
            snapshot: Mutex::new(document),
            events,
            cancel: CancellationToken::default(),
            child: None,
            mode: pg_agent_core::PermissionMode::Trust,
            workflow_host: Some(Arc::new(WorkflowHost::default())),
        });
        run.tools.bind(&run).unwrap();
        let services = Arc::new(Mutex::new(WorkflowServices::default()));
        configure_services(&services, &run, None).unwrap();
        (run, rx, services)
    }
    use pg_agent_core::{CancellationToken, MockModelAdapter, ModelResponse, ToolSpec};
    use pg_model::{
        Action, ActorId, AttrValue, Command, Decision, DocumentId, EdgeId, EventId, KindId, NodeId,
        Policy, Principal, PrincipalKind, ResolvedCommand, Transaction, TransactionId, Transform2D,
    };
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
    fn tool_executor_runs_registered_tool_without_approval() {
        let mut tools = CanvasToolkit::new().with_authorizer(|caller, spec, _| {
            caller.source == pg_agent_canvas_host::CallSource::Workflow && spec.name == "echo"
        });
        tools.register(EchoTool);
        let (_run, _rx, services) = fixture(Document::new(DocumentId::new()), Some(tools));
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
    fn workflow_retries_keep_original_move_key_after_rebinding() {
        use crate::app_state::tests::test_state;
        let mut s = test_state();
        let id = s.create_kind_at(
            KindId::from_u128(crate::node_registry::IMAGE),
            pg_model::Point2D::ORIGIN,
        );
        s.engine.policies_mut().add(Policy {
            id: "read".into(),
            effect: Decision::Allow,
            resource: Default::default(),
            actor: Default::default(),
            actions: vec![Action::Read],
        });
        let version = s.engine.version_of(id);
        let before = s.engine.event_log().len();
        let run_id = pg_workflow::RunId::new();
        let services = Arc::new(Mutex::new(WorkflowServices::default()));
        let mut prompts = 0;
        for x in [30, 30, 30, 30, 30, 30, 40] {
            let (events, rx) = async_channel::unbounded();
            let doc = s.engine.document().clone();
            let args =
                json!({"id":id,"expected_version":version,"document_id":doc.id,"x":x,"y":20});
            let run = Arc::new(runtime::Run {
                tools: s.tools.agent(),
                document: doc.id,
                snapshot: Mutex::new(doc),
                events,
                cancel: CancellationToken::default(),
                child: None,
                mode: pg_agent_core::PermissionMode::Trust,
                workflow_host: Some(Arc::new(WorkflowHost::default())),
            });
            run.tools.bind(&run).unwrap();
            configure_services(&services, &run, None).unwrap();
            let executor = ToolExecutor {
                services: services.clone(),
            };
            let worker = std::thread::spawn(move || {
                let mut attrs = Attributes::new();
                attrs.insert(WORKFLOW_TOOL_NAME_KEY, AttrValue::Str(MOVE_NODE.into()));
                attrs.insert(WORKFLOW_ARGUMENTS_KEY, AttrValue::Str(args.to_string()));
                let step = node(4, WORKFLOW_TOOL_KIND, attrs);
                let outcome = executor
                    .execute(&mut NodeExecutionContext {
                        run_id,
                        node: &step,
                        state: &mut json!({}),
                        variables: &mut Default::default(),
                    })
                    .unwrap();
                drop(run);
                outcome
            });
            while let Ok(event) = rx.recv_blocking() {
                match event {
                    Event::Ask(reply) => {
                        prompts += 1;
                        reply.send(true).unwrap();
                    }
                    Event::Apply(edit, reply) => {
                        let version = s.engine.change_count();
                        edit.apply(&mut s, version).unwrap();
                        reply.send(Ok(s.engine.document().clone())).unwrap();
                    }
                    _ => {}
                }
            }
            assert_eq!(
                matches!(worker.join().unwrap(), NodeOutcome::Finish { .. }),
                x == 30
            );
        }
        assert_eq!(prompts, 1);
        assert_eq!(s.engine.event_log().len(), before + 1);
    }

    #[test]
    fn subgraph_executor_runs_child_plan_and_merges_output() {
        let (_run, _rx, services) = fixture(document_with_workflow(), None);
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
        let (_run, _rx, services) = fixture(document_with_workflow(), None);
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
        let (_run, _rx, services) = fixture(document_with_workflow(), None);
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
