use super::*;

pub(in crate::workspace::agent) struct Port {
    snapshot: Document,
    run: Arc<Run>,
    caller: Caller,
    existing: bool,
}

impl Port {
    pub(in crate::workspace::agent) fn new(
        run: Arc<Run>,
        source: CallSource,
    ) -> Result<Self, PortError> {
        let actor = match source {
            CallSource::Agent if run.child.is_none() => agent_id(),
            #[cfg(feature = "workflow")]
            CallSource::Workflow if run.child.is_none() => workflow_id(),
            _ => return Err(rejected("调用主体不匹配")),
        };
        let mut snapshot = run.snapshot.lock().map_err(|_| PortError::Closed)?.clone();
        let expected = principal(actor, source);
        let existing = match snapshot.principals().get(&actor.get().as_u128()) {
            Some(p) if p == &expected => true,
            Some(_) => return Err(rejected("调用主体不匹配")),
            None => {
                snapshot.register_principal(expected);
                false
            }
        };
        let caller = Caller {
            actor,
            source,
            document_id: snapshot.id,
        };
        Ok(Self {
            snapshot,
            run,
            caller,
            existing,
        })
    }
    pub(super) fn edit(
        &self,
        transaction: Option<Transaction>,
        guard: Option<Box<MoveGuard>>,
    ) -> Edit {
        Edit {
            run: self.run.clone(),
            caller: self.caller,
            existing: self.existing,
            version: self.snapshot.change_count(),
            transaction,
            guard,
        }
    }
    fn apply(&mut self, edit: Edit) -> Result<(), PortError> {
        if !self.run.live() {
            return Err(rejected("任务已取消"));
        }
        let (reply, rx) = mpsc::channel();
        self.run
            .events
            .send_blocking(Event::Apply(edit, reply))
            .map_err(|_| rejected("窗口已关闭"))?;
        self.snapshot = loop {
            match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(result) => break result?,
                Err(mpsc::RecvTimeoutError::Timeout) if !self.run.events.is_closed() => continue,
                Err(_) => return Err(PortError::Closed),
            }
        };
        *self.run.snapshot.lock().map_err(|_| PortError::Closed)? = self.snapshot.clone();
        Ok(())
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
        self.apply(self.edit(Some(tx), None))
    }
    fn undo_last(&mut self) -> Result<(), PortError> {
        self.apply(self.edit(None, None))
    }
    fn submit_move(&mut self, tx: Transaction, guard: MoveGuard) -> Result<Receipt, MoveFailure> {
        let node = guard.request().node_id;
        self.apply(self.edit(Some(tx), Some(Box::new(guard))))?;
        Ok(Receipt {
            version: self.snapshot.version_of(node),
            change_id: self.snapshot.change_count(),
        })
    }
}

pub(super) struct Dispatcher(pub Arc<Run>);
impl Dispatcher {
    fn caller(&self) -> Caller {
        Caller {
            actor: agent_id(),
            source: CallSource::Agent,
            document_id: self.0.document,
        }
    }
    fn host(&self) -> AgentResult<HostTools<Port>> {
        Ok(HostTools::new(
            self.0.tools.registry(),
            Port::new(self.0.clone(), CallSource::Agent)?,
            agent_id(),
        ))
    }
}
impl ToolDispatcher for Dispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        self.0.tools.registry().discover(self.caller())
    }
    fn risk(&self, name: &str) -> Option<pg_agent_core::ToolRisk> {
        self.specs()
            .into_iter()
            .find(|s| s.name == name)
            .map(|s| s.risk)
    }
    fn allows(&self, name: &str, args: &Value) -> bool {
        self.0.live() && self.0.tools.registry().allows(self.caller(), name, args)
    }
    fn execute(&self, name: &str, args: &Value) -> AgentResult<String> {
        self.host()?.execute(name, args)
    }
    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        self.host()?.execute_with(call)
    }
}
