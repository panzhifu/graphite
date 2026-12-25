use super::{ToolRuntime, journal::Reservation};
use crate::{
    Decision, OperationError, OperationKind, OperationOutcome, OperationPhase, OperationRequest,
    OperationStatus, ToolMetadata, ToolRisk, ToolSpec,
};
use std::hash::Hash;

impl<B, P> ToolRuntime<B, P> {
    /// No eviction. All entry points must share this runtime for the full retry
    /// window. Across restarts use a durable host record or target idempotency.
    pub fn with_operation_limit(mut self, limit: usize) -> Self {
        self.journal.limit = limit;
        self
    }

    pub fn register_operation(
        &mut self,
        spec: ToolSpec,
        metadata: ToolMetadata,
        binding: B,
    ) -> bool {
        if metadata.version == 0
            || matches!(
                (metadata.kind, spec.risk),
                (OperationKind::Query, ToolRisk::Write)
                    | (
                        OperationKind::Reversible | OperationKind::Irreversible,
                        ToolRisk::ReadOnly
                    )
            )
        {
            return false;
        }
        let name = spec.name.clone();
        if !self.register(spec, binding) {
            return false;
        }
        self.metadata.insert(name, metadata);
        true
    }

    /// Host inspection. For callers, filter names with discover first.
    pub fn metadata(&self, name: &str) -> Option<ToolMetadata> {
        self.metadata.get(name).copied()
    }
}

impl<B, P: Clone + Eq + Hash> ToolRuntime<B, P> {
    fn access(
        &self,
        who: &P,
        request: &OperationRequest<'_>,
        mut check: impl FnMut(
            OperationPhase,
            &P,
            &OperationRequest<'_>,
            ToolMetadata,
        ) -> Result<Decision, OperationError>,
    ) -> Result<ToolMetadata, OperationError> {
        if !self.allows(who, request.name, request.arguments) {
            return Err(OperationError::Denied);
        }
        let meta = self.metadata(request.name).ok_or(OperationError::Denied)?;
        if request.id.trim().is_empty()
            || request.id.len() > 256
            || request.target.trim().is_empty()
        {
            return Err(OperationError::InvalidRequest);
        }
        check(OperationPhase::Access, who, request, meta)?;
        if request.version != meta.version {
            return Err(OperationError::VersionConflict);
        }
        if request.reversible_batch && meta.kind == OperationKind::Irreversible {
            return Err(OperationError::IrreversibleBatch);
        }
        Ok(meta)
    }

    /// Access checks live target access, including for status and replay. Confirm
    /// requires a fresh explicit host decision. Commit checks cancellation, target
    /// version and approval expiry. The binding owns the final atomic write check.
    pub fn invoke_operation(
        &self,
        who: &P,
        request: &OperationRequest<'_>,
        mut check: impl FnMut(
            OperationPhase,
            &P,
            &OperationRequest<'_>,
            ToolMetadata,
        ) -> Result<Decision, OperationError>,
        execute: impl FnOnce(&B, &OperationRequest<'_>) -> OperationOutcome,
    ) -> Result<OperationStatus, OperationError> {
        let meta = self.access(who, request, &mut check)?;
        let pending = match self.journal.reserve(who, request)? {
            Reservation::Replay(status) => return Ok(status),
            Reservation::New(pending) => pending,
        };
        let binding = self
            .bindings
            .get(request.name)
            .ok_or(OperationError::Denied)?;
        let risky = self.catalog.risk(request.name) != Some(ToolRisk::ReadOnly)
            || meta.kind == OperationKind::Irreversible;
        if risky && check(OperationPhase::Confirm, who, request, meta)? != Decision::Confirmed {
            return Err(OperationError::ConfirmationRequired);
        }
        if risky {
            self.access(who, request, &mut check)?;
        }
        check(OperationPhase::Commit, who, request, meta)?;
        if !self.allows(who, request.name, request.arguments) {
            return Err(OperationError::Denied);
        }
        pending.execute(|| execute(binding, request))
    }

    pub fn operation_status(
        &self,
        who: &P,
        request: &OperationRequest<'_>,
        check: impl FnMut(
            OperationPhase,
            &P,
            &OperationRequest<'_>,
            ToolMetadata,
        ) -> Result<Decision, OperationError>,
    ) -> Result<Option<OperationStatus>, OperationError> {
        self.access(who, request, check)?;
        self.journal.status(who, request)
    }

    /// Trusted host reconciliation only, using proof from the target. A timeout
    /// alone cannot justify NotCommitted. A stale attempt cannot unlock a retry.
    pub fn resolve_unknown(
        &self,
        who: &P,
        request: &OperationRequest<'_>,
        attempt: u64,
        outcome: OperationOutcome,
        check: impl FnMut(
            OperationPhase,
            &P,
            &OperationRequest<'_>,
            ToolMetadata,
        ) -> Result<Decision, OperationError>,
    ) -> Result<OperationStatus, OperationError> {
        self.access(who, request, check)?;
        self.journal.resolve(who, request, attempt, outcome)
    }
}
