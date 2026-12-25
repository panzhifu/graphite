#[cfg(feature = "agent")]
mod window;
#[cfg(feature = "agent")]
pub(crate) use window::WindowTools;

#[cfg(feature = "agent")]
mod port;
#[cfg(test)]
mod tests;

use crate::{app_state::AppState, ui_error::UiError};
use pg_error::ErrorCode;
use pg_model::{Action, MoveNodeRequest, NodeFlags, TransactionId, Vector2D};
use pg_shortcuts::actions;

#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalSource {
    Drag,
    Shortcut,
}

pub(crate) fn shortcut_delta(action: &str) -> Option<Vector2D> {
    let (x, y) = match action {
        actions::MOVE_LEFT => (-20., 0.),
        actions::MOVE_RIGHT => (20., 0.),
        actions::MOVE_UP => (0., -20.),
        actions::MOVE_DOWN => (0., 20.),
        _ => return None,
    };
    Some(Vector2D::from_f64(x, y))
}

impl AppState {
    pub(crate) fn move_shortcut(&mut self, delta: Vector2D) {
        if self.tool.is_dragging()
            || self.resize.is_some()
            || self.slider.is_some()
            || self.create_start.is_some()
        {
            return;
        }
        let moves = pg_interaction::tool::shortcut_moves(
            &self.engine,
            &self.selection,
            delta,
            self.collision_options,
        );
        self.move_local(LocalSource::Shortcut, moves);
    }

    pub(crate) fn move_local(&mut self, source: LocalSource, moves: Vec<MoveNodeRequest>) {
        let Some(first) = moves.first() else {
            return;
        };
        let operation = first.operation_id;
        let before = self.engine.change_count();
        let result = self.submit_moves(source, moves);
        if let Err(code) = result {
            self.edit_error = Some(UiError::local(code));
        }
        log::debug!(target:"graphite::movement","operation={operation} source={source:?} phase=submit result={result:?} changed={}",self.engine.change_count()!=before);
    }

    fn submit_moves(
        &mut self,
        source: LocalSource,
        moves: Vec<MoveNodeRequest>,
    ) -> Result<(), ErrorCode> {
        let doc = self.engine.document();
        let principal = doc
            .principals()
            .get(&self.actor.get().as_u128())
            .ok_or(ErrorCode::PermissionDenied)?;
        if doc.local_actor() != self.actor
            || moves.iter().any(|r| {
                doc.id != r.document_id
                    || !doc.is_node_visible(r.node_id)
                    || doc
                        .nodes()
                        .get(r.node_id)
                        .is_none_or(|n| n.flags.contains(NodeFlags::LOCKED))
                    || !doc.can(principal, Action::Read, r.node_id)
                    || !doc.can(principal, Action::Write, r.node_id)
            })
        {
            return Err(ErrorCode::PermissionDenied);
        }
        #[cfg(feature = "agent")]
        if let [request] = moves.as_slice() {
            return port::run(self, source, request.clone());
        }
        #[cfg(not(feature = "agent"))]
        let _ = source;
        let outcome = pg_interaction::tool::plan_moves(
            doc,
            moves,
            self.actor,
            TransactionId::new(),
            &mut doc.lamport(),
        );
        match outcome {
            pg_interaction::ToolOutcome::Commands(commands) => {
                self.commit_commands(commands);
                self.edit_error.as_ref().map_or(Ok(()), |e| Err(e.code))
            }
            pg_interaction::ToolOutcome::None => Ok(()),
            pg_interaction::ToolOutcome::Rejected { code, .. } => Err(code),
            _ => Err(ErrorCode::CommandRejected),
        }
    }
}
