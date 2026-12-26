//! Idempotency journal for host operations that require retry-safe semantics.
//!
//! The journal is keyed by access identity and operation ID, and remembers the
//! full request fingerprint. A committed replay returns the original outcome
//! without executing again; a changed request with the same ID is rejected.

use pg_tool_api::{OperationError, OperationOutcome, OperationRequest, OperationStatus};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, RandomState};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

type Key<A> = (A, String);
type Entries<A> = HashMap<Key<A>, Entry>;

struct Entry {
    fingerprint: [u64; 2],
    attempt: u64,
    status: OperationStatus,
}

pub struct OperationJournal<A> {
    entries: Mutex<Entries<A>>,
    seeds: [RandomState; 2],
    limit: AtomicUsize,
}

impl<A> Default for OperationJournal<A> {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            seeds: Default::default(),
            limit: AtomicUsize::new(4096),
        }
    }
}

impl<A> OperationJournal<A> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limit(self, limit: usize) -> Self {
        self.limit.store(limit, Ordering::Relaxed);
        self
    }

    pub fn set_limit(&self, limit: usize) {
        self.limit.store(limit, Ordering::Relaxed);
    }

    fn lock(&self) -> Result<MutexGuard<'_, Entries<A>>, OperationError> {
        self.entries.lock().map_err(|_| OperationError::Unavailable)
    }

    fn fingerprint(&self, request: &OperationRequest<'_>) -> [u64; 2] {
        self.seeds.each_ref().map(|state| state.hash_one(request))
    }
}

impl<A: Clone + Eq + Hash> OperationJournal<A> {
    pub fn status(
        &self,
        who: &A,
        request: &OperationRequest<'_>,
    ) -> Result<Option<OperationStatus>, OperationError> {
        let fingerprint = self.fingerprint(request);
        let key = (who.clone(), request.id.to_owned());
        match self.lock()?.get(&key) {
            Some(entry) if entry.fingerprint != fingerprint => Err(OperationError::IdConflict),
            Some(entry) => Ok(Some(entry.status)),
            None => Ok(None),
        }
    }

    pub fn reserve(
        &self,
        who: &A,
        request: &OperationRequest<'_>,
    ) -> Result<Reservation<'_, A>, OperationError> {
        let fingerprint = self.fingerprint(request);
        let key = (who.clone(), request.id.to_owned());
        let mut entries = self.lock()?;
        let attempt = match entries.get(&key) {
            Some(entry) if entry.fingerprint != fingerprint => {
                return Err(OperationError::IdConflict);
            }
            Some(entry) if entry.status != OperationStatus::NotCommitted => {
                return Ok(Reservation::Replay(entry.status));
            }
            Some(entry) => entry
                .attempt
                .checked_add(1)
                .ok_or(OperationError::Capacity)?,
            None if entries.len() >= self.limit.load(Ordering::Relaxed) => {
                return Err(OperationError::Capacity);
            }
            None => 1,
        };
        entries.insert(
            key.clone(),
            Entry {
                fingerprint,
                attempt,
                status: OperationStatus::InProgress,
            },
        );
        Ok(Reservation::New(Pending {
            journal: self,
            key,
            attempt,
            executing: false,
            finished: false,
        }))
    }

    pub fn resolve(
        &self,
        who: &A,
        request: &OperationRequest<'_>,
        attempt: u64,
        outcome: OperationOutcome,
    ) -> Result<OperationStatus, OperationError> {
        let fingerprint = self.fingerprint(request);
        let key = (who.clone(), request.id.to_owned());
        let mut entries = self.lock()?;
        let entry = entries
            .get_mut(&key)
            .ok_or(OperationError::StaleResolution)?;
        if entry.fingerprint != fingerprint {
            return Err(OperationError::IdConflict);
        }
        if entry.status != (OperationStatus::Unknown { attempt })
            || outcome == OperationOutcome::Unknown
        {
            return Err(OperationError::StaleResolution);
        }
        entry.status = status(outcome, attempt);
        Ok(entry.status)
    }
}

fn status(outcome: OperationOutcome, attempt: u64) -> OperationStatus {
    match outcome {
        OperationOutcome::Committed(receipt) => OperationStatus::Committed(receipt),
        OperationOutcome::NotCommitted => OperationStatus::NotCommitted,
        OperationOutcome::Unknown => OperationStatus::Unknown { attempt },
    }
}

pub enum Reservation<'a, A: Clone + Eq + Hash> {
    Replay(OperationStatus),
    New(Pending<'a, A>),
}

pub struct Pending<'a, A: Clone + Eq + Hash> {
    journal: &'a OperationJournal<A>,
    key: Key<A>,
    attempt: u64,
    executing: bool,
    finished: bool,
}

impl<A: Clone + Eq + Hash> Pending<'_, A> {
    pub fn execute(
        mut self,
        run: impl FnOnce() -> OperationOutcome,
    ) -> Result<OperationStatus, OperationError> {
        self.executing = true;
        let result = status(run(), self.attempt);
        self.finish(result)?;
        Ok(result)
    }

    fn finish(&mut self, result: OperationStatus) -> Result<(), OperationError> {
        let mut entries = self.journal.lock()?;
        let entry = entries
            .get_mut(&self.key)
            .ok_or(OperationError::Unavailable)?;
        entry.status = result;
        self.finished = true;
        Ok(())
    }
}

impl<A: Clone + Eq + Hash> Drop for Pending<'_, A> {
    fn drop(&mut self) {
        if !self.finished {
            let result = if self.executing {
                OperationStatus::Unknown {
                    attempt: self.attempt,
                }
            } else {
                OperationStatus::NotCommitted
            };
            let _ = self.finish(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_tool_api::Receipt;
    use serde_json::json;

    fn request<'a>(args: &'a serde_json::Value) -> OperationRequest<'a> {
        OperationRequest {
            id: "job-1",
            name: "set",
            version: 1,
            target: "project/item",
            expected_version: Some(7),
            arguments: args,
            reversible_batch: false,
        }
    }

    #[test]
    fn replay_is_idempotent_and_changed_requests_conflict() {
        let journal = OperationJournal::<&str>::new();
        let args = json!({"a": 1});
        let req = request(&args);
        let committed = OperationStatus::Committed(Some(Receipt {
            version: 8,
            change_id: 42,
        }));
        let Reservation::New(pending) = journal.reserve(&"agent", &req).unwrap() else {
            panic!()
        };
        assert_eq!(
            pending
                .execute(|| OperationOutcome::Committed(Some(Receipt {
                    version: 8,
                    change_id: 42
                })))
                .unwrap(),
            committed
        );
        assert!(matches!(
            journal.reserve(&"agent", &req).unwrap(),
            Reservation::Replay(status) if status == committed
        ));
        let changed_args = json!({"a": 2});
        let changed = request(&changed_args);
        assert_eq!(
            journal.reserve(&"agent", &changed).err(),
            Some(OperationError::IdConflict)
        );
        assert_eq!(journal.status(&"other", &req).unwrap(), None);
    }

    #[test]
    fn unknown_attempt_resolves_only_with_matching_proof() {
        let journal = OperationJournal::<&str>::new();
        let args = json!({});
        let req = request(&args);
        let Reservation::New(pending) = journal.reserve(&"a", &req).unwrap() else {
            panic!()
        };
        let status = pending.execute(|| OperationOutcome::Unknown).unwrap();
        assert_eq!(status, OperationStatus::Unknown { attempt: 1 });
        assert_eq!(
            journal.resolve(&"a", &req, 2, OperationOutcome::NotCommitted),
            Err(OperationError::StaleResolution)
        );
        assert_eq!(
            journal.resolve(&"a", &req, 1, OperationOutcome::Unknown),
            Err(OperationError::StaleResolution)
        );
        assert_eq!(
            journal.resolve(&"a", &req, 1, OperationOutcome::NotCommitted),
            Ok(OperationStatus::NotCommitted)
        );
        let Reservation::New(pending) = journal.reserve(&"a", &req).unwrap() else {
            panic!()
        };
        assert_eq!(
            pending
                .execute(|| OperationOutcome::Committed(None))
                .unwrap(),
            OperationStatus::Committed(None)
        );
    }

    #[test]
    fn limit_fails_closed_and_in_progress_blocks_duplicate() {
        let journal = OperationJournal::<&str>::new().with_limit(1);
        let args = json!({});
        let req = request(&args);
        let first = journal.reserve(&"a", &req).unwrap();
        assert!(matches!(
            journal.reserve(&"a", &req).unwrap(),
            Reservation::Replay(OperationStatus::InProgress)
        ));
        let other = OperationRequest { id: "job-2", ..req };
        assert_eq!(
            journal.reserve(&"a", &other).err(),
            Some(OperationError::Capacity)
        );
        drop(first);
    }
}
