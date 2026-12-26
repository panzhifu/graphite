use crate::{
    ActorId, CommandEngine, Conflict, Document, EngineError, Transaction, TransactionId, UndoEntry,
    UndoManager,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryDirection {
    Execute,
    Undo,
    Redo,
}

impl HistoryDirection {
    fn inverse(self) -> Self {
        match self {
            Self::Execute | Self::Redo => Self::Undo,
            Self::Undo => Self::Redo,
        }
    }
}

/// Target is a stable, namespaced identity. Payload is an opaque request on
/// execute and the application's most recent receipt on subsequent calls.
#[derive(Clone, PartialEq, Eq)]
pub struct BusinessChange {
    pub operation: String,
    pub implementation: u32,
    pub target: String,
    pub expected_version: u64,
    pub payload: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct BusinessReceipt {
    pub version: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusinessRejection {
    MissingHandler,
    PermissionDenied,
    VersionConflict,
    Rejected,
    Unconfirmed,
}

/// Check the exact implementation, authorization, version and reversibility
/// without writes. Apply must repeat the checks atomically with the write,
/// returning a fresh version. Only Unconfirmed may have changed the target.
pub trait BusinessHandler {
    fn check(
        &self,
        direction: HistoryDirection,
        change: &BusinessChange,
    ) -> Result<(), BusinessRejection>;
    fn apply(
        &mut self,
        direction: HistoryDirection,
        change: &BusinessChange,
    ) -> Result<BusinessReceipt, BusinessRejection>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryError {
    Canvas(EngineError),
    CanvasChanged,
    InvalidGroup,
    Business {
        index: usize,
        reason: BusinessRejection,
    },
    RecoveryRequired,
}

impl From<Conflict> for HistoryError {
    fn from(value: Conflict) -> Self {
        Self::Canvas(value.into())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BusinessUnit {
    steps: Vec<BusinessChange>,
    previous: BTreeMap<String, u64>,
    external_epoch: u64,
    plugins: Vec<String>,
}

impl std::fmt::Debug for BusinessUnit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BusinessUnit")
            .field("count", &self.steps.len())
            .finish_non_exhaustive()
    }
}

impl BusinessUnit {
    pub(crate) fn rebind(&mut self, target: &str, old: u64, new: u64) {
        for change in &mut self.steps {
            if change.target == target && change.expected_version == old {
                change.expected_version = new;
            }
        }
    }

    fn check(
        &self,
        direction: HistoryDirection,
        handler: &dyn BusinessHandler,
    ) -> Result<BTreeMap<String, u64>, HistoryError> {
        let mut versions = BTreeMap::new();
        for (index, change) in self.steps.iter().enumerate() {
            if change.target.is_empty()
                || change.operation.is_empty()
                || versions
                    .insert(change.target.clone(), change.expected_version)
                    .is_some_and(|v| v != change.expected_version)
            {
                return Err(HistoryError::InvalidGroup);
            }
            handler
                .check(direction, change)
                .map_err(|reason| HistoryError::Business { index, reason })?;
        }
        Ok(versions)
    }

    fn apply(
        &mut self,
        index: usize,
        direction: HistoryDirection,
        handler: &mut dyn BusinessHandler,
    ) -> Result<(), BusinessRejection> {
        let change = &mut self.steps[index];
        let receipt = handler.apply(direction, change)?;
        if receipt.version <= change.expected_version {
            return Err(BusinessRejection::Unconfirmed);
        }
        change.payload = receipt.payload;
        let target = change.target.clone();
        let old = change.expected_version;
        self.rebind(&target, old, receipt.version);
        Ok(())
    }

    fn update_neighbors(&self, manager: &mut UndoManager, before: &BTreeMap<String, u64>) {
        for change in &self.steps {
            if let Some(&version) = before.get(&change.target)
                && version != change.expected_version
            {
                manager.rebind(&change.target, version, change.expected_version);
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PendingRecovery {
    pub direction: HistoryDirection,
    pub failure: HistoryError,
    pub compensation_failure: Option<(usize, BusinessRejection)>,
    outstanding: Vec<usize>,
    initial: BTreeMap<String, u64>,
    unit: BusinessUnit,
}

impl std::fmt::Debug for PendingRecovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingRecovery")
            .field("direction", &self.direction)
            .field("outstanding", &self.outstanding)
            .finish_non_exhaustive()
    }
}

impl PendingRecovery {
    pub fn outstanding(&self) -> &[usize] {
        &self.outstanding
    }
    pub fn changes(&self) -> &[BusinessChange] {
        &self.unit.steps
    }

    fn compensate(
        mut self: Box<Self>,
        manager: &mut UndoManager,
        handler: &mut dyn BusinessHandler,
    ) -> Result<(), HistoryError> {
        if matches!(
            self.failure,
            HistoryError::Business {
                reason: BusinessRejection::Unconfirmed,
                ..
            }
        ) || matches!(
            self.compensation_failure,
            Some((_, BusinessRejection::Unconfirmed))
        ) {
            manager.recovery = Some(self);
            return Err(HistoryError::RecoveryRequired);
        }
        let inverse = self.direction.inverse();
        while let Some(&index) = self.outstanding.last() {
            if let Err(reason) = handler
                .check(inverse, &self.unit.steps[index])
                .and_then(|()| self.unit.apply(index, inverse, handler))
            {
                self.compensation_failure = Some((index, reason));
                manager.recovery = Some(self);
                return Err(HistoryError::RecoveryRequired);
            }
            self.outstanding.pop();
        }
        self.unit.update_neighbors(manager, &self.initial);
        if self.direction != HistoryDirection::Execute {
            manager.set_business(self.direction == HistoryDirection::Redo, Some(self.unit));
        }
        Ok(())
    }
}

impl CommandEngine {
    pub fn retry_compensation(
        &mut self,
        handler: &mut dyn BusinessHandler,
    ) -> Result<bool, HistoryError> {
        let manager = &mut self.document.undo_manager;
        let Some(pending) = manager.recovery.take() else {
            return Ok(false);
        };
        pending.compensate(manager, handler)?;
        Ok(true)
    }

    pub fn execute_business(
        &mut self,
        actor: ActorId,
        canvas: Option<Transaction>,
        changes: Vec<BusinessChange>,
        handler: &mut dyn BusinessHandler,
    ) -> Result<TransactionId, HistoryError> {
        self.ensure_ready()?;
        if changes.is_empty()
            || self.document.local_actor.is_some_and(|a| a != actor)
            || !self.principals().contains_key(&actor.get().as_u128())
        {
            return Err(HistoryError::InvalidGroup);
        }
        if let Some(tx) = &canvas {
            if tx.actor != actor
                || tx
                    .commands
                    .iter()
                    .any(|cmd| matches!(cmd.payload, crate::ResolvedCommand::Custom { .. }))
            {
                return Err(HistoryError::InvalidGroup);
            }
            self.check(tx).map_err(HistoryError::Canvas)?;
        }
        let transaction = canvas.as_ref().map_or_else(TransactionId::new, |tx| tx.id);
        let unit = BusinessUnit {
            steps: changes,
            previous: BTreeMap::new(),
            external_epoch: self.undo_manager().external_epoch,
            plugins: self
                .plugins()
                .plugin_ids()
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };
        self.run_unit(HistoryDirection::Execute, unit, handler, |doc| {
            if let Some(tx) = canvas {
                let mut staged = doc.clone();
                if !staged.commit_collecting_silent(tx)?.is_empty() {
                    *doc = staged;
                    return Ok(());
                }
            }
            doc.set_local_actor(actor);
            doc.undo_manager
                .push(UndoEntry::new(transaction, vec![], vec![]));
            Ok(())
        })?;
        Ok(transaction)
    }

    pub fn undo_with(
        &mut self,
        handler: &mut dyn BusinessHandler,
    ) -> Result<Option<TransactionId>, HistoryError> {
        self.replay_with(HistoryDirection::Undo, handler)
    }

    pub fn redo_with(
        &mut self,
        handler: &mut dyn BusinessHandler,
    ) -> Result<Option<TransactionId>, HistoryError> {
        self.replay_with(HistoryDirection::Redo, handler)
    }

    fn ensure_ready(&self) -> Result<(), HistoryError> {
        if self.undo_manager().pending_recovery().is_some() {
            return Err(HistoryError::RecoveryRequired);
        }
        Ok(())
    }

    fn replay_with(
        &mut self,
        direction: HistoryDirection,
        handler: &mut dyn BusinessHandler,
    ) -> Result<Option<TransactionId>, HistoryError> {
        self.ensure_ready()?;
        let redo = direction == HistoryDirection::Redo;
        let manager = self.undo_manager();
        let Some(entry) = (if redo {
            manager.redo_entry()
        } else {
            manager.undo_entry()
        }) else {
            return Ok(None);
        };
        let id = entry.transaction;
        let Some(unit) = manager.business(redo) else {
            if redo {
                self.redo()?;
            } else {
                self.undo()?;
            }
            return Ok(Some(id));
        };
        let mixed = !entry.op_ids.is_empty();
        if mixed {
            if manager.external_epoch != unit.external_epoch
                || self.plugins().plugin_ids() != unit.plugins
            {
                return Err(HistoryError::CanvasChanged);
            }
            self.check_replay(entry, redo)?;
        }
        self.run_unit(direction, unit.clone(), handler, |doc| {
            if mixed {
                let mut staged = doc.clone();
                staged.undo_manager.set_business(redo, None);
                if redo {
                    staged.redo_via_manager()?;
                } else {
                    staged.undo_via_manager()?;
                }
                *doc = staged;
            } else if redo {
                doc.undo_manager.finish_redo(Vec::new());
            } else {
                doc.undo_manager.finish_undo();
            }
            Ok(())
        })?;
        Ok(Some(id))
    }

    fn check_replay(&self, entry: &UndoEntry, redo: bool) -> Result<(), HistoryError> {
        use crate::{Action, Decision, InverseOp, ResolvedCommand};
        let actor = self.local_actor();
        let principal = self
            .principals()
            .get(&actor.get().as_u128())
            .ok_or(HistoryError::CanvasChanged)?;
        let payloads = self.recorded_payloads(entry)?;
        for (command, inverse) in payloads.iter().zip(&entry.inverses) {
            let mut action = crate::document::action_for(command);
            let resource = match (redo, inverse) {
                (false, InverseOp::RemoveNode(id)) => {
                    action = Action::Delete;
                    self.inherited_attributes(*id)?
                }
                (false, InverseOp::RemoveEdge(id)) => {
                    action = Action::Delete;
                    self.resource_attributes(&ResolvedCommand::RemoveEdge { id: *id })?
                }
                (
                    false,
                    InverseOp::RestoreNode {
                        node, components, ..
                    },
                ) => {
                    for (_, component, values) in components {
                        self.components()
                            .validate_values(*component, values)
                            .map_err(|_| HistoryError::CanvasChanged)?;
                    }
                    action = Action::Create;
                    node.attributes.clone()
                }
                (
                    false,
                    InverseOp::SetComponent {
                        component,
                        old: Some(values),
                        ..
                    },
                ) => {
                    self.components()
                        .validate_values(*component, values)
                        .map_err(|_| HistoryError::CanvasChanged)?;
                    self.resource_attributes(command)?
                }
                (false, InverseOp::RestoreEdge { edge, .. }) => {
                    if action == Action::Delete {
                        action = Action::Create;
                    }
                    edge.attributes.clone()
                }
                _ => self.resource_attributes(command)?,
            };
            self.plugins()
                .validate(actor, action, command)
                .map_err(|e| HistoryError::Canvas(EngineError::Plugin(e)))?;
            if self.policies().evaluate(principal, &resource, action) != Decision::Allow {
                return Err(Conflict::Invalid {
                    reason: "permission denied".into(),
                }
                .into());
            }
        }
        Ok(())
    }

    fn run_unit(
        &mut self,
        direction: HistoryDirection,
        mut unit: BusinessUnit,
        handler: &mut dyn BusinessHandler,
        publish: impl FnOnce(&mut Document) -> Result<(), HistoryError>,
    ) -> Result<(), HistoryError> {
        let initial = unit.check(direction, handler)?;
        let mut outstanding = Vec::new();
        let count = unit.steps.len();
        let result = (0..count)
            .try_for_each(|n| {
                let index = if direction == HistoryDirection::Undo {
                    count - 1 - n
                } else {
                    n
                };
                unit.apply(index, direction, handler)
                    .map_err(|reason| HistoryError::Business { index, reason })?;
                outstanding.push(index);
                Ok(())
            })
            .and_then(|()| publish(&mut self.document));
        let manager = &mut self.document.undo_manager;
        if let Err(failure) = result {
            let pending = Box::new(PendingRecovery {
                direction,
                failure: failure.clone(),
                compensation_failure: None,
                outstanding,
                initial,
                unit,
            });
            pending.compensate(manager, handler)?;
            return Err(failure);
        }
        unit.update_neighbors(manager, &unit.previous);
        unit.previous = initial;
        manager.set_business(direction == HistoryDirection::Undo, Some(unit));
        Ok(())
    }
}
