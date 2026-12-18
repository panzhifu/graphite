//! Host-provided workflow node executors.
//!
//! These executors need services owned by `pg-app` (model provider, tool
//! registry, canvas event channel). They are registered into the generic
//! `pg_workflow::NodeExecutorRegistry` only when the `workflow` feature is on.

use super::runtime::{self, Event, Port};
use async_channel::Sender;
use pg_agent_core::{
    CancellationToken, Message, ModelAdapter, ModelRequest, ToolContext, ToolRegistry,
};
use pg_model::{AttrValue, Attributes, Document};
use pg_workflow::{
    NodeExecutionContext, NodeExecutor, NodeExecutorRegistry, NodeOutcome, WORKFLOW_ARGUMENTS_KEY,
    WORKFLOW_LLM_STEP_KIND, WORKFLOW_OUTPUT_KEY, WORKFLOW_PROMPT_KEY, WORKFLOW_TOOL_KIND,
    WORKFLOW_TOOL_NAME_KEY, WorkflowError, WorkflowHost, WorkflowRuntime,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};

pub(super) struct WorkflowServices {
    document: Option<Document>,
    events: Option<Sender<Event>>,
    model: Option<Arc<dyn ModelAdapter>>,
    tools: Option<Arc<ToolRegistry>>,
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
    pub(super) fn configure(
        &mut self,
        document: Document,
        events: Sender<Event>,
        model: Option<Arc<dyn ModelAdapter>>,
        tools: Arc<ToolRegistry>,
        cancel: CancellationToken,
    ) {
        self.document = Some(document);
        self.events = Some(events);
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
    tools: Arc<ToolRegistry>,
    cancel: CancellationToken,
) {
    if let Ok(mut guard) = services.lock() {
        guard.configure(document, events, model, tools, cancel);
    }
}

pub(super) fn create_workflow_host()
-> Result<(Arc<WorkflowHost>, Arc<Mutex<WorkflowServices>>), WorkflowError> {
    let services = Arc::new(Mutex::new(WorkflowServices::default()));
    let mut registry = NodeExecutorRegistry::new();
    registry.register(Box::new(LlmStepExecutor {
        services: services.clone(),
    }))?;
    registry.register(Box::new(ToolExecutor {
        services: services.clone(),
    }))?;
    let runtime = WorkflowRuntime::with_executors(registry);
    Ok((Arc::new(WorkflowHost::new(runtime)), services))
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
                guard.events.clone(),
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
            match approve(&events, &tool_name, &arguments, &cancel) {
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

        let mut port = Port::new(document, events, cancel);
        let mut tool_ctx = ToolContext::new(&mut port, runtime::agent_id());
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

fn approve(
    events: &Sender<Event>,
    name: &str,
    arguments: &Value,
    cancel: &CancellationToken,
) -> Result<bool, ()> {
    let (reply, rx) = mpsc::channel();
    events.send_blocking(Event::Ask(reply)).map_err(|_| ())?;
    if cancel.is_cancelled() {
        return Ok(false);
    }
    let _ = (name, arguments);
    rx.recv().map_err(|_| ())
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
    use pg_agent_core::{Message, MockModelAdapter, ModelResponse, Tool, ToolResult, ToolSpec};
    use pg_model::NodeId;
    use pg_workflow::{
        WORKFLOW_OUTPUT_KEY, WORKFLOW_PROMPT_KEY, WORKFLOW_TOOL_NAME_KEY, WorkflowNode,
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

    struct EchoTool;

    impl Tool for EchoTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "echo".into(),
                description: "echo args".into(),
                parameters: json!({"type": "object"}),
                risk: pg_agent_core::ToolRisk::ReadOnly,
            }
        }

        fn execute(
            &self,
            _ctx: &mut ToolContext<'_>,
            arguments: &Value,
        ) -> pg_agent_core::AgentResult<String> {
            Ok(arguments.to_string())
        }
    }

    #[test]
    fn tool_executor_runs_registered_tool_without_approval() {
        let mut tools = ToolRegistry::new();
        tools.register(EchoTool);
        let (events, _rx) = async_channel::bounded(4);
        let services = Arc::new(Mutex::new(WorkflowServices {
            document: Some(Document::new(pg_model::DocumentId::new())),
            events: Some(events),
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

    #[allow(dead_code)]
    fn ensure_message_type(_: Message) {}
    #[allow(dead_code)]
    fn ensure_result_type(_: ToolResult) {}
}
