use crate::context::{CallSource, Caller, CanvasContext};
use crate::toolkit::{CanvasServices, Identity};
use crate::{CanvasPort, PortError, failed, unavailable};
use pg_agent_core::{AgentError, AgentResult, CancellationToken, ToolRisk, ToolSpec};
use pg_model::{
    Action, Command, Conflict, Document, DocumentId, EngineError, EventId, Fixed, MOVE_NODE,
    MoveNodeOutcome, MoveNodeRequest, NodeId, OperationId, Point2D, Transaction, TransactionId,
    plan_move_node,
};
use pg_tool_api::{
    OperationError, OperationOutcome, OperationRequest, OperationStatus, Receipt, ToolCapability,
    ToolOutput, ToolOutputSpec,
};
use pg_tool_runtime::{ListToolsContext, Reservation, Tool, ToolCall};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    hash::{DefaultHasher, Hash, Hasher},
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
    services: Arc<CanvasServices>,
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
        if !self.services.raw_authorize(&self.caller, &spec, None)
            || !self
                .services
                .raw_authorize(&self.caller, &spec, Some(&self.arguments))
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
        ..Default::default()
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

fn agent_operation(
    session_id: &str,
    call_id: &str,
    arguments: &Value,
) -> Result<(String, MoveNodeRequest), OperationError> {
    if session_id.trim().is_empty() || call_id.trim().is_empty() {
        return Err(OperationError::InvalidRequest);
    }
    let key = format!("agent:{}:{session_id}:{call_id}", session_id.len());
    let request = move_request(correlation_id(&key), arguments)?;
    Ok((key, request))
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveNodeArgs {
    document_id: String,
    id: String,
    expected_version: u64,
    x: f64,
    y: f64,
}

pub(crate) struct MoveNodeTool {
    services: Arc<CanvasServices>,
}

impl MoveNodeTool {
    pub(crate) fn new(services: Arc<CanvasServices>) -> Self {
        Self { services }
    }
}

impl Tool<CanvasContext> for MoveNodeTool {
    type Args = MoveNodeArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        MOVE_NODE
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "Move a node to absolute coordinates using its previously read version.".into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        move_spec().parameters
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::Write
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("canvas.write").ok()
    }

    fn capabilities(&self) -> pg_tool_api::ToolCapabilities {
        pg_tool_api::ToolCapabilities::from_risk(self.risk()).with_cancel()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CanvasContext,
        call: &ToolCall<'_>,
        args: MoveNodeArgs,
    ) -> AgentResult<ToolOutput> {
        let caller = ctx.caller();
        let arguments = json!({
            "document_id": args.document_id,
            "id": args.id,
            "expected_version": args.expected_version,
            "x": args.x,
            "y": args.y,
        });
        let (key, request) =
            agent_operation(call.session_id, call.call_id, &arguments).map_err(|_| failed())?;
        let status = self
            .services
            .invoke_move_ctx(ctx, caller, &request, &arguments, call.cancellation, &key)
            .map_err(move_error)?;
        move_output(status, &request)
    }
}

fn move_output(status: OperationStatus, request: &MoveNodeRequest) -> AgentResult<ToolOutput> {
    let value = match status {
        OperationStatus::Committed(Some(receipt)) => json!({
            "moved": request.node_id,
            "x": request.target.x.to_f64(),
            "y": request.target.y.to_f64(),
            "version": receipt.version,
            "change_id": receipt.change_id
        }),
        OperationStatus::Committed(None) => json!({"unchanged": request.node_id}),
        OperationStatus::InProgress => json!({"status": "in_progress"}),
        OperationStatus::Unknown { .. } => {
            return Err(AgentError::ToolFailed {
                name: MOVE_NODE.into(),
                message: "commit unknown; verify before retry".into(),
            });
        }
        OperationStatus::NotCommitted => return Err(failed()),
    };
    Ok(ToolOutput::json(value))
}

fn move_error(error: OperationError) -> AgentError {
    match error {
        OperationError::Cancelled => AgentError::Cancelled,
        OperationError::Denied => unavailable(),
        OperationError::VersionConflict | OperationError::IdConflict => AgentError::ToolFailed {
            name: MOVE_NODE.into(),
            message: error.to_string(),
        },
        OperationError::ConfirmationRequired => AgentError::ToolFailed {
            name: MOVE_NODE.into(),
            message: "approval required".into(),
        },
        other => AgentError::ToolFailed {
            name: MOVE_NODE.into(),
            message: other.to_string(),
        },
    }
}

impl CanvasServices {
    pub(crate) fn invoke_move(
        self: &Arc<Self>,
        port: &mut (impl CanvasPort + ?Sized),
        approval: MoveApproval<'_>,
        arguments: &Value,
    ) -> Result<OperationStatus, OperationError> {
        let MoveApproval {
            caller,
            id,
            request,
            cancellation,
        } = approval;
        if !self.authorize_runtime(&caller, &move_spec(), None)
            || !self.authorize_runtime(&caller, &move_spec(), Some(arguments))
        {
            return Err(OperationError::Denied);
        }
        if id.trim().is_empty() || id.len() > 256 {
            return Err(OperationError::InvalidRequest);
        }
        let target = format!(
            "{}/{}@{},{}",
            request.document_id,
            request.node_id,
            request.target.x.raw(),
            request.target.y.raw()
        );
        if target.trim().is_empty() {
            return Err(OperationError::InvalidRequest);
        }
        access(port.document(), caller, request, cancellation)?;
        let operation = OperationRequest {
            id,
            name: MOVE_NODE,
            version: 1,
            target: &target,
            expected_version: Some(request.expected_version),
            arguments,
            reversible_batch: false,
        };
        let identity = Identity(caller);
        let pending = match self.journal.reserve(&identity, &operation)? {
            Reservation::Replay(status) => return Ok(status),
            Reservation::New(pending) => pending,
        };
        let expires = Cell::new(None);
        if !matches!(caller.source, CallSource::Drag | CallSource::Shortcut) {
            let deadline = self
                .approval(&MoveApproval {
                    caller,
                    id,
                    request,
                    cancellation,
                })
                .ok_or(OperationError::ConfirmationRequired)?;
            expires.set(Some(deadline));
        }
        // Re-check live access, cancellation and confirmation before the write.
        access(port.document(), caller, request, cancellation)?;
        if expires.get().is_some_and(|t| Instant::now() >= t) {
            return Err(OperationError::ConfirmationRequired);
        }
        if !self.authorize_runtime(&caller, &move_spec(), Some(arguments)) {
            return Err(OperationError::Denied);
        }
        let mut failure = None;
        let status = {
            let guard = MoveGuard {
                caller,
                request: request.clone(),
                arguments: arguments.clone(),
                cancellation: cancellation.clone(),
                expires: expires.get(),
                services: self.clone(),
            };
            let outcome = match guard.submit(port) {
                Ok(receipt) => OperationOutcome::Committed(receipt),
                Err(MoveFailure::Unknown) => OperationOutcome::Unknown,
                Err(MoveFailure::Rejected(error)) => {
                    failure = Some(error);
                    OperationOutcome::NotCommitted
                }
            };
            pending.execute(|| outcome)?
        };
        if let Some(failure) = failure {
            return Err(failure);
        }
        log::debug!(
            target: "pg_agent_canvas_host::movement",
            "operation={} source={:?} result={status:?}",
            request.operation_id,
            caller.source
        );
        Ok(status)
    }
}
