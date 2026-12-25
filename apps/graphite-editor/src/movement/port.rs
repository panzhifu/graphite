use super::{AppState, ErrorCode, LocalSource};
use pg_agent_canvas_host::{CallSource, CanvasPort, OperationError, OperationStatus, PortError};
use pg_agent_core::CancellationToken;
use pg_model::{ActorId, CommandEngine, Document, MoveNodeRequest, Revision, Transaction};

struct LocalPort<'a> {
    engine: &'a mut CommandEngine,
    committed: bool,
}

impl CanvasPort for LocalPort<'_> {
    fn document(&self) -> &Document {
        self.engine.document()
    }
    fn next_revision(&mut self, actor: ActorId) -> Revision {
        self.engine.revision_for(actor)
    }
    fn undo_last(&mut self) -> Result<(), PortError> {
        Err(PortError::Closed)
    }
    fn submit(&mut self, mut tx: Transaction) -> Result<(), PortError> {
        if tx.actor != self.engine.local_actor() || self.committed {
            return Err(PortError::Closed);
        }
        pg_model::group::append_fit_commands(self.engine, &mut tx.commands);
        self.engine.submit_silent(tx).map_err(PortError::Rejected)?;
        self.committed = true;
        Ok(())
    }
}

pub(super) fn run(
    state: &mut AppState,
    source: LocalSource,
    request: MoveNodeRequest,
) -> Result<(), ErrorCode> {
    let source = match source {
        LocalSource::Drag => CallSource::Drag,
        LocalSource::Shortcut => CallSource::Shortcut,
    };
    let tools = state.tools.agent().registry();
    let mut port = LocalPort {
        engine: &mut state.engine,
        committed: false,
    };
    let result = tools.move_node(
        &mut port,
        state.actor,
        source,
        request,
        &CancellationToken::default(),
    );
    match result {
        Ok(OperationStatus::Committed(_)) => {
            if port.committed {
                state.cancel_drag();
                state.transaction_recorded();
            }
            Ok(())
        }
        Err(OperationError::Denied) => Err(ErrorCode::PermissionDenied),
        Err(OperationError::VersionConflict) => Err(ErrorCode::StaleData),
        _ => Err(ErrorCode::CommandRejected),
    }
}
