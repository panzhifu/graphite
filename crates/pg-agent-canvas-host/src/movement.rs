use crate::{
    CallSource, Caller, CanvasPort, PortError, ToolRegistry,
    registry::{Access, Binding, Identity},
};
use pg_agent_core::{CancellationToken, ToolInvocation};
use pg_model::{
    Action, ActorId, Command, Conflict, Document, DocumentId, EngineError, EventId, Fixed,
    MOVE_NODE, MoveNodeOutcome, MoveNodeRequest, NodeId, OperationId, Point2D, Transaction,
    TransactionId, plan_move_node,
};
use pg_tool_api::{
    Decision, OperationError, OperationKind, OperationOutcome, OperationPhase, OperationRequest,
    OperationStatus, Receipt, ToolMetadata, ToolRisk, ToolSpec,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell, RefMut},
    hash::{DefaultHasher, Hash, Hasher},
    ops::DerefMut,
    sync::Arc,
    time::Instant,
};

pub struct MoveApproval<'a> {
    pub caller: Caller,
    pub id: &'a str,
    pub request: &'a MoveNodeRequest,
    pub cancellation: &'a CancellationToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveFailure {
    Rejected(OperationError),
    Unknown,
}
impl From<OperationError> for MoveFailure {
    fn from(e: OperationError) -> Self {
        Self::Rejected(e)
    }
}
impl From<PortError> for MoveFailure {
    fn from(error: PortError) -> Self {
        match error {
            PortError::Closed => Self::Unknown,
            PortError::Rejected(EngineError::Document(Conflict::VersionMismatch { .. })) => {
                Self::Rejected(OperationError::VersionConflict)
            }
            PortError::Rejected(_) => Self::Rejected(OperationError::Denied),
        }
    }
}

pub struct MoveGuard {
    caller: Caller,
    request: MoveNodeRequest,
    arguments: Value,
    cancellation: CancellationToken,
    expires: Option<Instant>,
    authorize: Arc<Access>,
}
impl MoveGuard {
    pub fn request(&self) -> &MoveNodeRequest {
        &self.request
    }
    pub fn caller(&self) -> Caller {
        self.caller
    }
    pub fn check(&self, doc: &Document) -> Result<(), OperationError> {
        let spec = move_spec();
        if !(self.authorize)(&self.caller, &spec, None)
            || !(self.authorize)(&self.caller, &spec, Some(&self.arguments))
        {
            return Err(OperationError::Denied);
        }
        access(doc, self.caller, &self.request, &self.cancellation)?;
        if self
            .expires
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(OperationError::ConfirmationRequired);
        }
        if doc.version_of(self.request.node_id) != self.request.expected_version {
            return Err(OperationError::VersionConflict);
        }
        Ok(())
    }
    fn submit(self, port: &mut (impl CanvasPort + ?Sized)) -> Result<Option<Receipt>, MoveFailure> {
        self.check(port.document())?;
        let actor = self.caller.actor;
        let outcome = plan_move_node(port.document(), actor, self.request.clone())
            .map_err(|_| OperationError::Denied)?;
        let MoveNodeOutcome::Planned(plan) = outcome else {
            return Ok(None);
        };
        let tx = TransactionId::new();
        let command = Command::new(
            EventId::new(),
            tx,
            actor,
            port.next_revision(actor),
            vec![plan.read_set],
            plan.command,
        );
        port.submit_move(Transaction::new(tx, actor, vec![command]), self)
            .map(Some)
    }
}
fn access(
    doc: &Document,
    caller: Caller,
    request: &MoveNodeRequest,
    cancellation: &CancellationToken,
) -> Result<(), OperationError> {
    if cancellation.is_cancelled() {
        return Err(OperationError::Cancelled);
    }
    if caller.source == CallSource::Child
        || caller.document_id != doc.id
        || request.document_id != doc.id
    {
        return Err(OperationError::Denied);
    }
    let principal = doc
        .principals()
        .get(&caller.actor.get().as_u128())
        .ok_or(OperationError::Denied)?;
    if !doc.can(principal, Action::Read, request.node_id)
        || !doc.can(principal, Action::Write, request.node_id)
    {
        return Err(OperationError::Denied);
    }
    Ok(())
}

fn move_spec() -> ToolSpec {
    ToolSpec {
        name: MOVE_NODE.into(),
        description: "Move a node to absolute coordinates using its previously read version."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "document_id": {"type":"string"},
                "id": {"type":"string"},
                "expected_version": {"type":"integer", "minimum":0},
                "x": {"type":"number"},
                "y": {"type":"number"}
            },
            "required": ["document_id", "id", "expected_version", "x", "y"],
            "additionalProperties": false
        }),
        risk: ToolRisk::Write,
    }
}

pub fn move_request(
    operation_id: OperationId,
    args: &Value,
) -> Result<MoveNodeRequest, OperationError> {
    let invalid = OperationError::InvalidRequest;
    if args.as_object().is_none_or(|obj| obj.len() != 5) {
        return Err(invalid);
    }
    let coordinate = |name: &str| {
        args[name]
            .as_f64()
            .filter(|n| *n > Fixed::MIN.to_f64() && *n < Fixed::MAX.to_f64())
            .ok_or(invalid)
    };
    Ok(MoveNodeRequest {
        operation_id,
        document_id: DocumentId::parse(args["document_id"].as_str().ok_or(invalid)?)
            .map_err(|_| invalid)?,
        node_id: NodeId::parse(args["id"].as_str().ok_or(invalid)?).map_err(|_| invalid)?,
        expected_version: args["expected_version"].as_u64().ok_or(invalid)?,
        target: Point2D::from_f64(coordinate("x")?, coordinate("y")?),
    })
}

// The journal uses the full key. The model needs a fixed-size correlation ID.
fn correlation_id(key: &str) -> OperationId {
    let mut hash = DefaultHasher::new();
    key.hash(&mut hash);
    let hi = hash.finish();
    hi.hash(&mut hash);
    OperationId::from_u128((u128::from(hi) << 64) | u128::from(hash.finish()))
}

pub(crate) fn agent_move(
    call: &ToolInvocation<'_>,
) -> Result<(String, MoveNodeRequest), OperationError> {
    let session = call.session_id.as_str();
    let call_id = call.call_id.as_str();
    if session.trim().is_empty() || call_id.trim().is_empty() {
        return Err(OperationError::InvalidRequest);
    }
    let key = format!("agent:{}:{session}:{call_id}", session.len());
    let request = move_request(correlation_id(&key), call.arguments)?;
    Ok((key, request))
}

impl ToolRegistry {
    pub fn register_move(&mut self) -> bool {
        self.runtime.register_operation(
            move_spec(),
            ToolMetadata {
                version: 1,
                kind: OperationKind::Reversible,
            },
            Binding::Move,
        )
    }
    /// Supply an authenticated source and the original request on every retry.
    /// A committed replay is a receipt, never a second command to submit.
    pub fn move_node(
        &self,
        port: &mut dyn CanvasPort,
        actor: ActorId,
        source: CallSource,
        request: MoveNodeRequest,
        cancellation: &CancellationToken,
    ) -> Result<OperationStatus, OperationError> {
        let caller = Caller {
            actor,
            source,
            document_id: port.document().id,
        };
        let id = request.operation_id.to_string();
        let arguments = json!({"document_id":request.document_id,"id":request.node_id,"expected_version":request.expected_version,"x":request.target.x.to_f64(),"y":request.target.y.to_f64()});
        let port = RefCell::new(port);
        self.invoke_move(
            || Ok(RefMut::map(port.borrow_mut(), |p| &mut **p)),
            MoveApproval {
                caller,
                id: &id,
                request: &request,
                cancellation,
            },
            &arguments,
        )
    }
    pub(crate) fn invoke_move<P: CanvasPort + ?Sized, G: DerefMut<Target = P>>(
        &self,
        port: impl Fn() -> Result<G, OperationError>,
        approval: MoveApproval<'_>,
        arguments: &Value,
    ) -> Result<OperationStatus, OperationError> {
        let MoveApproval {
            caller,
            id,
            request,
            cancellation,
        } = approval;
        let target = format!(
            "{}/{}@{},{}",
            request.document_id,
            request.node_id,
            request.target.x.raw(),
            request.target.y.raw()
        );
        let operation = OperationRequest {
            id,
            name: MOVE_NODE,
            version: 1,
            target: &target,
            expected_version: Some(request.expected_version),
            arguments,
            reversible_batch: false,
        };
        let expires = Cell::new(None);
        let mut failure = None;
        let mut stage = OperationPhase::Access;
        let status = self.runtime.invoke_operation(
            &Identity(caller),
            &operation,
            |phase, _, _, _| {
                stage = phase;
                match phase {
                    OperationPhase::Access => {
                        access(port()?.document(), caller, request, cancellation)?
                    }
                    OperationPhase::Confirm => {
                        if !matches!(caller.source, CallSource::Drag | CallSource::Shortcut) {
                            let deadline = (self.approval)(&approval)
                                .ok_or(OperationError::ConfirmationRequired)?;
                            expires.set(Some(deadline));
                        }
                        return Ok(Decision::Confirmed);
                    }
                    OperationPhase::Commit => {
                        if cancellation.is_cancelled() {
                            return Err(OperationError::Cancelled);
                        }
                        if expires.get().is_some_and(|t| Instant::now() >= t) {
                            return Err(OperationError::ConfirmationRequired);
                        }
                    }
                }
                Ok(Decision::Allow)
            },
            |_, _| {
                let guard = MoveGuard {
                    caller,
                    request: request.clone(),
                    arguments: arguments.clone(),
                    cancellation: cancellation.clone(),
                    expires: expires.get(),
                    authorize: self.authorize.clone(),
                };
                match port()
                    .map_err(MoveFailure::from)
                    .and_then(|mut p| guard.submit(&mut *p))
                {
                    Ok(receipt) => OperationOutcome::Committed(receipt),
                    Err(MoveFailure::Unknown) => OperationOutcome::Unknown,
                    Err(MoveFailure::Rejected(error)) => {
                        failure = Some(error);
                        OperationOutcome::NotCommitted
                    }
                }
            },
        );
        let result = failure.map_or(status, Err);
        log::debug!(target:"pg_agent_canvas_host::movement", "operation={} source={:?} phase={stage:?} result={result:?}",request.operation_id,caller.source);
        result
    }
}
