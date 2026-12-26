use super::*;
use pg_agent_core::{PermissionDecision, PermissionPolicy};
use std::sync::Weak;
use std::time::{Duration, Instant};

#[derive(Default, Clone)]
pub(in crate::workspace::agent) struct Current(Arc<Mutex<Weak<Run>>>);

impl Current {
    pub(in crate::workspace::agent) fn get(&self) -> Option<Arc<Run>> {
        self.0.lock().ok()?.upgrade().filter(|run| run.live())
    }
}

pub(crate) struct AgentTools {
    registry: Arc<CanvasToolkit>,
    active: Arc<AtomicBool>,
    current: Current,
}

impl AgentTools {
    #[cfg(all(test, feature = "workflow"))]
    pub(in crate::workspace::agent) fn fixture(tools: Option<CanvasToolkit>) -> Self {
        let mut window = Self::new(vec![], Arc::new(AtomicBool::new(true)));
        if let Some(registry) = tools {
            window.registry = Arc::new(registry);
        }
        window
    }
    pub(crate) fn new(plugins: Vec<AgentToolDescriptor>, active: Arc<AtomicBool>) -> Self {
        let current = Current::default();
        let enabled = active.clone();
        let valid = active.clone();
        let access = current.clone();
        let confirmation = current.clone();
        let names: Vec<_> = plugins.iter().map(|p| p.id.clone()).collect();
        let registry = canvas_tool_registry(graphite_notes::SIMPLE_NOTE_KIND, plugins.clone())
            .with_text_access(text::EditorText)
            .with_plugin_access(move |descriptor| {
                enabled.load(Ordering::Acquire) && plugins.contains(descriptor)
            })
            .with_authorizer(move |caller, spec, args| {
                if !valid.load(Ordering::Acquire) {
                    return false;
                }
                if matches!(caller.source, CallSource::Drag | CallSource::Shortcut) {
                    return spec.name == MOVE_NODE;
                }
                let run = access.get();
                if let Some(run) = &run {
                    if !run.permits(*caller, spec) {
                        return false;
                    }
                } else if args.is_some()
                    || caller.source != CallSource::Agent
                    || caller.actor != agent_id()
                {
                    return false;
                }
                match spec.name.as_str() {
                    "canvas.query_graph"
                    | "canvas.create_node"
                    | "canvas.edit_text"
                    | "canvas.connect_nodes"
                    | "canvas.undo"
                    | "canvas.set_attribute"
                    | "canvas.delete_node"
                    | "canvas.invoke_node_operation"
                    | MOVE_NODE => true,
                    "workflow.start" | "workflow.status" | "workflow.events" | "workflow.step"
                    | "workflow.run" | "workflow.cancel" => {
                        caller.source == CallSource::Agent && cfg!(feature = "workflow")
                    }
                    _ => spec.name.starts_with("plugin.") && names.contains(&spec.name),
                }
            })
            .with_move_approval(move |approval| {
                let run = confirmation.get()?;
                if &run.cancel != approval.cancellation
                    || approval.request.document_id != run.document
                {
                    return None;
                }
                run.ask()
            });
        #[cfg(feature = "workflow")]
        let registry = {
            let mut registry = registry;
            register_workflow_tools(&mut registry, current.clone());
            registry
        };
        Self {
            registry: Arc::new(registry),
            active,
            current,
        }
    }
    pub(crate) fn registry(&self) -> Arc<CanvasToolkit> {
        self.registry.clone()
    }
    pub(in crate::workspace::agent) fn bind(&self, run: &Arc<Run>) -> AgentResult<()> {
        let mut slot = self.current.0.lock().map_err(|_| PortError::Closed)?;
        if !run.live() || slot.upgrade().is_some() {
            return Err(AgentError::InvalidEvent(
                "窗口正在执行其他任务或授权已失效".into(),
            ));
        }
        *slot = Arc::downgrade(run);
        Ok(())
    }
    pub(super) fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
}

pub(in crate::workspace::agent) struct Run {
    pub tools: Arc<AgentTools>,
    pub events: Sender<Event>,
    pub cancel: CancellationToken,
    pub document: pg_model::DocumentId,
    pub mode: PermissionMode,
    pub child: Option<ActorId>,
    pub snapshot: Mutex<Document>,
    #[cfg(feature = "workflow")]
    pub workflow_host: Option<Arc<WorkflowHost>>,
}

impl Run {
    pub fn live(&self) -> bool {
        self.tools.active() && !self.cancel.is_cancelled() && !self.events.is_closed()
    }
    fn permits(&self, caller: Caller, spec: &ToolSpec) -> bool {
        if self.document != caller.document_id
            || PermissionPolicy::new(self.mode).decide(spec.risk) == PermissionDecision::Deny
        {
            return false;
        }
        match caller.source {
            CallSource::Child => {
                self.child == Some(caller.actor) && spec.name == "canvas.query_graph"
            }
            CallSource::Agent => self.child.is_none() && caller.actor == agent_id(),
            #[cfg(feature = "workflow")]
            CallSource::Workflow => {
                self.child.is_none()
                    && self.workflow_host.is_some()
                    && caller.actor == workflow_id()
            }
            _ => false,
        }
    }
    pub fn ask(&self) -> Option<Instant> {
        self.ask_until(Instant::now() + Duration::from_secs(60))
    }
    pub(super) fn ask_until(&self, deadline: Instant) -> Option<Instant> {
        if !self.live() || Instant::now() >= deadline {
            return None;
        }
        let (reply, rx) = mpsc::channel();
        self.events.send_blocking(Event::Ask(reply)).ok()?;
        while self.live() && Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(true) if self.live() && Instant::now() < deadline => return Some(deadline),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Ok(true) => break,
            }
        }
        self.cancel.cancel();
        None
    }
}

pub(super) struct Approval(pub Arc<Run>);
impl ApprovalResolver for Approval {
    fn approve(&self, name: &str, _: &Value) -> AgentResult<bool> {
        Ok(if name == MOVE_NODE {
            self.0.live()
        } else {
            self.0.ask().is_some()
        })
    }
}
