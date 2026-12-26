use crate::{OperationError, OperationOutcome, OperationRequest, OperationStatus};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, RandomState};
use std::sync::{Mutex, MutexGuard};

type Key<P> = (P, String);
type Entries<P> = HashMap<Key<P>, Entry>;

struct Entry {
    fingerprint: [u64; 2],
    attempt: u64,
    status: OperationStatus,
}

pub(super) struct Journal<P> {
    entries: Mutex<Entries<P>>,
    seeds: [RandomState; 2],
    pub limit: usize,
}

impl<P> Default for Journal<P> {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            seeds: Default::default(),
            limit: 4096,
        }
    }
}

impl<P: Clone + Eq + Hash> Journal<P> {
    fn lock(&self) -> Result<MutexGuard<'_, Entries<P>>, OperationError> {
        self.entries.lock().map_err(|_| OperationError::Unavailable)
    }

    // Per-instance fingerprints avoid retaining target names or arguments.
    fn fingerprint(&self, request: &OperationRequest<'_>) -> [u64; 2] {
        self.seeds.each_ref().map(|state| state.hash_one(request))
    }

    pub fn status(
        &self,
        who: &P,
        request: &OperationRequest<'_>,
    ) -> Result<Option<OperationStatus>, OperationError> {
        let fingerprint = self.fingerprint(request);
        let key = (who.clone(), request.id.to_owned());
        match self.lock()?.get(&key) {
            Some(e) if e.fingerprint != fingerprint => Err(OperationError::IdConflict),
            Some(e) => Ok(Some(e.status)),
            None => Ok(None),
        }
    }

    pub fn reserve(
        &self,
        who: &P,
        request: &OperationRequest<'_>,
    ) -> Result<Reservation<'_, P>, OperationError> {
        let fingerprint = self.fingerprint(request);
        let key = (who.clone(), request.id.to_owned());
        let mut entries = self.lock()?;
        let attempt = match entries.get(&key) {
            Some(e) if e.fingerprint != fingerprint => return Err(OperationError::IdConflict),
            Some(e) if e.status != OperationStatus::NotCommitted => {
                return Ok(Reservation::Replay(e.status));
            }
            Some(e) => e.attempt.checked_add(1).ok_or(OperationError::Capacity)?,
            None if entries.len() >= self.limit => return Err(OperationError::Capacity),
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
        who: &P,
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

pub(super) enum Reservation<'a, P: Clone + Eq + Hash> {
    Replay(OperationStatus),
    New(Pending<'a, P>),
}

pub(super) struct Pending<'a, P: Clone + Eq + Hash> {
    journal: &'a Journal<P>,
    key: Key<P>,
    attempt: u64,
    executing: bool,
    finished: bool,
}

impl<P: Clone + Eq + Hash> Pending<'_, P> {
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

impl<P: Clone + Eq + Hash> Drop for Pending<'_, P> {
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
