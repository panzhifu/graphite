//! SQLite handle for the durable orchestration tables.

use std::path::Path;
use std::time::Duration;

use pg_error::{AppError, AppResult, ErrorCode};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

use super::{
    CommitBatch, CommitOutcome, CompanyEvent, EffectFailure, MAX_EFFECT_ATTEMPTS, OutboxEffect,
    PersistedProjection, PruneOutcome, StoredEvent, commit_in, init_schema, invalid, now_secs,
};
use crate::company_workbench::sqlite::error::sqlite;

/// One SQLite-backed orchestrator handle.
pub struct DurableOrchestrator {
    connection: Connection,
}

impl DurableOrchestrator {
    pub fn open(path: &Path) -> AppResult<Self> {
        let connection = Connection::open(path)
            .map_err(|error| sqlite("opening durable orchestrator", error))?;
        Self::from_connection(connection)
    }

    pub fn in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory()
            .map_err(|error| sqlite("opening in-memory orchestrator", error))?;
        Self::from_connection(connection)
    }

    pub fn from_connection(connection: Connection) -> AppResult<Self> {
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(|error| sqlite("configuring orchestrator timeout", error))?;
        init_schema(&connection)?;
        Ok(Self { connection })
    }

    pub fn commit(&mut self, batch: CommitBatch) -> AppResult<CommitOutcome> {
        let now = now_secs();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sqlite("starting orchestration transaction", error))?;
        let outcome = commit_in(&tx, &batch, now)?;
        tx.commit()
            .map_err(|error| sqlite("committing orchestration transaction", error))?;
        Ok(outcome)
    }

    pub fn events_after(&self, after_seq: i64, limit: usize) -> AppResult<Vec<StoredEvent>> {
        let limit = i64::try_from(limit.clamp(1, 500)).unwrap_or(500);
        let mut statement = self
            .connection
            .prepare(
                "SELECT seq, event_id, kind, entity_id, schema_version, payload, created_at
                 FROM company_events WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2",
            )
            .map_err(|error| sqlite("preparing company events", error))?;
        let rows = statement
            .query_map(params![after_seq, limit], stored_event_row)
            .map_err(|error| sqlite("querying company events", error))?;
        let mut events = Vec::new();
        for row in rows {
            events.push(row.map_err(|error| sqlite("reading company event", error))??);
        }
        Ok(events)
    }

    pub fn events_for_entity(&self, entity_id: &str, limit: usize) -> AppResult<Vec<StoredEvent>> {
        let limit = i64::try_from(limit.clamp(1, 500)).unwrap_or(500);
        let mut statement = self
            .connection
            .prepare(
                "SELECT seq, event_id, kind, entity_id, schema_version, payload, created_at
                 FROM company_events WHERE entity_id = ?1 ORDER BY seq DESC LIMIT ?2",
            )
            .map_err(|error| sqlite("preparing entity events", error))?;
        let rows = statement
            .query_map(params![entity_id, limit], stored_event_row)
            .map_err(|error| sqlite("querying entity events", error))?;
        let mut events = Vec::new();
        for row in rows {
            events.push(row.map_err(|error| sqlite("reading entity event", error))??);
        }
        events.reverse();
        Ok(events)
    }

    pub fn event_count(&self) -> AppResult<usize> {
        let count: i64 = self
            .connection
            .query_row("SELECT COUNT(*) FROM company_events", [], |row| row.get(0))
            .map_err(|error| sqlite("counting company events", error))?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    pub fn projection(&self, name: &str) -> AppResult<Option<PersistedProjection>> {
        let row = self
            .connection
            .query_row(
                "SELECT name, schema_version, last_seq, state, updated_at
                 FROM company_projections WHERE name = ?1",
                params![name],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| sqlite("reading company projection", error))?;
        let Some((name, schema_version, last_seq, state, updated_at)) = row else {
            return Ok(None);
        };
        let state: Value = serde_json::from_str(&state).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("invalid persisted projection state: {error}"),
            )
        })?;
        Ok(Some(PersistedProjection {
            name,
            schema_version: u32::try_from(schema_version.max(0)).unwrap_or(0),
            last_seq,
            state,
            updated_at,
        }))
    }

    pub fn receipt(&self, key: &str) -> AppResult<Option<Value>> {
        let existing: Option<String> = self
            .connection
            .query_row(
                "SELECT result FROM company_receipts WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| sqlite("reading command receipt", error))?;
        Ok(existing.map(|result| serde_json::from_str(&result).unwrap_or(Value::String(result))))
    }

    pub fn claim_next_effect(
        &mut self,
        owner: &str,
        owner_pid: u32,
        now: i64,
        lease_secs: i64,
    ) -> AppResult<Option<OutboxEffect>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sqlite("starting effect claim", error))?;
        let candidate: Option<i64> = tx
            .query_row(
                "SELECT o.id FROM company_outbox o
                 WHERE o.status = 'pending'
                   AND o.attempts < ?1
                   AND NOT EXISTS (
                       SELECT 1 FROM company_outbox inflight
                       WHERE inflight.lane = o.lane AND inflight.status = 'in_flight'
                   )
                 ORDER BY o.priority ASC, o.id ASC
                 LIMIT 1",
                params![i64::from(MAX_EFFECT_ATTEMPTS)],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| sqlite("selecting outbox effect", error))?;
        let Some(id) = candidate else {
            tx.commit()
                .map_err(|error| sqlite("finishing empty effect claim", error))?;
            return Ok(None);
        };
        let lease_until = now.saturating_add(lease_secs);
        tx.execute(
            "UPDATE company_outbox
             SET status = 'in_flight', attempts = attempts + 1, owner = ?1, owner_pid = ?2,
                 lease_until = ?3, updated_at = ?4
             WHERE id = ?5 AND status = 'pending'",
            params![owner, i64::from(owner_pid), lease_until, now, id],
        )
        .map_err(|error| sqlite("claiming outbox effect", error))?;
        let effect = read_effect_by_id(&tx, id)?;
        tx.commit()
            .map_err(|error| sqlite("committing effect claim", error))?;
        Ok(Some(effect))
    }

    pub fn complete_effect(&mut self, effect_id: &str) -> AppResult<()> {
        self.connection
            .execute(
                "UPDATE company_outbox
                 SET status = 'done', owner = NULL, owner_pid = NULL, lease_until = NULL,
                     updated_at = ?1
                 WHERE effect_id = ?2 AND status = 'in_flight'",
                params![now_secs(), effect_id],
            )
            .map_err(|error| sqlite("completing outbox effect", error))?;
        Ok(())
    }

    pub fn release_effect(&mut self, effect_id: &str) -> AppResult<()> {
        self.connection
            .execute(
                "UPDATE company_outbox
                 SET status = 'pending', owner = NULL, owner_pid = NULL, lease_until = NULL,
                     attempts = CASE WHEN attempts > 0 THEN attempts - 1 ELSE 0 END,
                     updated_at = ?1
                 WHERE effect_id = ?2 AND status = 'in_flight'",
                params![now_secs(), effect_id],
            )
            .map_err(|error| sqlite("releasing outbox effect", error))?;
        Ok(())
    }

    pub fn fail_effect(
        &mut self,
        effect_id: &str,
        error: &str,
        retryable: bool,
    ) -> AppResult<EffectFailure> {
        let now = now_secs();
        let row: Option<(String, i64)> = self
            .connection
            .query_row(
                "SELECT status, attempts FROM company_outbox WHERE effect_id = ?1",
                params![effect_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| sqlite("reading outbox failure state", error))?;
        let Some((status, attempts)) = row else {
            return Err(invalid("outbox effect not found"));
        };
        if status != "in_flight" {
            return Ok(if status == "failed" {
                EffectFailure::Failed
            } else {
                EffectFailure::Requeued
            });
        }
        let error: String = error.chars().take(500).collect();
        let attempts = u32::try_from(attempts.max(0)).unwrap_or(0);
        if retryable && attempts < MAX_EFFECT_ATTEMPTS {
            self.connection
                .execute(
                    "UPDATE company_outbox
                     SET status = 'pending', owner = NULL, owner_pid = NULL, lease_until = NULL,
                         last_error = ?1, updated_at = ?2
                     WHERE effect_id = ?3 AND status = 'in_flight'",
                    params![error, now, effect_id],
                )
                .map_err(|error| sqlite("requeuing outbox effect", error))?;
            Ok(EffectFailure::Requeued)
        } else {
            self.connection
                .execute(
                    "UPDATE company_outbox
                     SET status = 'failed', owner = NULL, owner_pid = NULL, lease_until = NULL,
                         last_error = ?1, updated_at = ?2
                     WHERE effect_id = ?3 AND status = 'in_flight'",
                    params![error, now, effect_id],
                )
                .map_err(|error| sqlite("failing outbox effect", error))?;
            Ok(EffectFailure::Failed)
        }
    }

    /// Requeue in-flight effects whose owner process is gone or whose lease
    /// expired. Effects that already exhausted attempts are marked failed.
    pub fn recover_lost_effects(&mut self, current_pid: u32, now: i64) -> AppResult<usize> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sqlite("starting outbox recovery", error))?;
        let lost = "status = 'in_flight' AND (
                owner_pid IS NULL
                OR owner_pid != ?3
                OR (lease_until IS NOT NULL AND lease_until <= ?1)
            )";
        let failed_sql = format!(
            "UPDATE company_outbox
             SET status = 'failed', owner = NULL, owner_pid = NULL, lease_until = NULL,
                 last_error = COALESCE(last_error, 'recovered after lost owner; attempt limit reached'),
                 updated_at = ?1
             WHERE {lost} AND attempts >= ?2"
        );
        tx.execute(
            &failed_sql,
            params![now, i64::from(MAX_EFFECT_ATTEMPTS), i64::from(current_pid)],
        )
        .map_err(|error| sqlite("failing exhausted outbox effects", error))?;
        let requeue_sql = format!(
            "UPDATE company_outbox
             SET status = 'pending', owner = NULL, owner_pid = NULL, lease_until = NULL,
                 last_error = 'recovered after lost owner', updated_at = ?1
             WHERE {lost} AND attempts < ?2"
        );
        let requeued = tx
            .execute(
                &requeue_sql,
                params![now, i64::from(MAX_EFFECT_ATTEMPTS), i64::from(current_pid)],
            )
            .map_err(|error| sqlite("requeuing lost outbox effects", error))?;
        tx.commit()
            .map_err(|error| sqlite("committing outbox recovery", error))?;
        Ok(requeued)
    }

    pub fn outbox_effect(&self, effect_id: &str) -> AppResult<Option<OutboxEffect>> {
        let row = self
            .connection
            .query_row(
                "SELECT id, effect_id, lane, kind, schema_version, payload, status, attempts,
                        owner, owner_pid, lease_until, last_error, priority, created_at, updated_at
                 FROM company_outbox WHERE effect_id = ?1",
                params![effect_id],
                outbox_effect_row,
            )
            .optional()
            .map_err(|error| sqlite("reading outbox effect", error))?;
        row.transpose()
    }

    pub fn pending_effect_count(&self, kind: &str) -> AppResult<usize> {
        let count: i64 = self
            .connection
            .query_row(
                "SELECT COUNT(*) FROM company_outbox WHERE kind = ?1 AND status = 'pending'",
                params![kind],
                |row| row.get(0),
            )
            .map_err(|error| sqlite("counting pending effects", error))?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    /// Highest sequence already removed by event retention.
    pub fn pruned_through_seq(&self) -> AppResult<i64> {
        meta_seq(&self.connection, "pruned_through_seq")
    }

    /// Prune events covered by every persisted projection checkpoint. Events
    /// at or after `before_seq` are kept, as are all projections, outbox
    /// effects, receipts and domain tables.
    pub fn prune_events_before(&mut self, before_seq: i64) -> AppResult<PruneOutcome> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sqlite("starting event retention", error))?;
        let covered: Option<i64> = tx
            .query_row("SELECT MIN(last_seq) FROM company_projections", [], |row| {
                row.get::<_, Option<i64>>(0)
            })
            .map_err(|error| sqlite("reading projection checkpoint", error))?;
        let Some(covered) = covered else {
            return Err(invalid(
                "cannot prune company events without a persisted projection checkpoint",
            ));
        };
        let limit = before_seq.saturating_sub(1).min(covered);
        let previous = meta_seq(&tx, "pruned_through_seq")?;
        let deleted = if limit > previous {
            let deleted = tx
                .execute("DELETE FROM company_events WHERE seq <= ?1", params![limit])
                .map_err(|error| sqlite("pruning company events", error))?;
            tx.execute(
                "INSERT INTO company_orchestration_meta(key, value) VALUES ('pruned_through_seq', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![limit.to_string()],
            )
            .map_err(|error| sqlite("recording event retention watermark", error))?;
            deleted
        } else {
            0
        };
        let through = previous.max(limit);
        tx.commit()
            .map_err(|error| sqlite("committing event retention", error))?;
        Ok(PruneOutcome {
            deleted,
            pruned_through_seq: through,
        })
    }

    /// Keep the newest `keep_last` events and prune older ones that are
    /// already covered by every projection checkpoint.
    pub fn prune_events_to_keep(&mut self, keep_last: usize) -> AppResult<PruneOutcome> {
        let max_seq: i64 = self
            .connection
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM company_events",
                [],
                |row| row.get(0),
            )
            .map_err(|error| sqlite("reading latest event sequence", error))?;
        let keep_last = i64::try_from(keep_last).unwrap_or(i64::MAX);
        let keep_from = max_seq.saturating_sub(keep_last).saturating_add(1);
        if max_seq == 0 || keep_from <= 1 {
            let through = self.pruned_through_seq()?;
            return Ok(PruneOutcome {
                deleted: 0,
                pruned_through_seq: through,
            });
        }
        self.prune_events_before(keep_from)
    }

    /// Extend the lease of an in-flight effect owned by `owner` on `owner_pid`.
    pub fn heartbeat_effect(
        &mut self,
        effect_id: &str,
        owner: &str,
        owner_pid: u32,
        now: i64,
        lease_secs: i64,
    ) -> AppResult<bool> {
        let lease_until = now.saturating_add(lease_secs);
        let changed = self
            .connection
            .execute(
                "UPDATE company_outbox
                 SET lease_until = ?1, updated_at = ?2
                 WHERE effect_id = ?3 AND status = 'in_flight'
                   AND owner = ?4 AND owner_pid = ?5",
                params![lease_until, now, effect_id, owner, i64::from(owner_pid)],
            )
            .map_err(|error| sqlite("heartbeating outbox effect", error))?;
        Ok(changed == 1)
    }

    /// Upgrade one persisted projection from an older schema version using
    /// the caller-provided migration. Downgrades and future versions fail;
    /// `last_seq` is preserved so new events are never replayed twice.
    pub fn migrate_projection<F>(
        &mut self,
        name: &str,
        target_version: u32,
        migrate: F,
    ) -> AppResult<bool>
    where
        F: FnOnce(Value) -> AppResult<Value>,
    {
        if target_version > super::CURRENT_PROJECTION_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "projection {name} target version {target_version} is newer than supported {}",
                    super::CURRENT_PROJECTION_VERSION
                ),
            ));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sqlite("starting projection migration", error))?;
        let row: Option<(i64, i64, String)> = tx
            .query_row(
                "SELECT schema_version, last_seq, state FROM company_projections WHERE name = ?1",
                params![name],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| sqlite("reading projection for migration", error))?;
        let Some((schema_version, last_seq, state_text)) = row else {
            return Err(invalid(format!("company projection `{name}` not found")));
        };
        let version = u32::try_from(schema_version.max(0)).unwrap_or(0);
        if version == target_version {
            tx.commit()
                .map_err(|error| sqlite("finishing projection migration", error))?;
            return Ok(false);
        }
        if version > target_version {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "cannot downgrade company projection {name} from schema version {version} to {target_version}"
                ),
            ));
        }
        let state: Value = serde_json::from_str(&state_text).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("invalid persisted projection state: {error}"),
            )
        })?;
        let migrated = migrate(state)?;
        let next_text = serde_json::to_string(&migrated).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("failed to encode migrated projection: {error}"),
            )
        })?;
        tx.execute(
            "UPDATE company_projections
             SET schema_version = ?1, state = ?2, updated_at = ?3
             WHERE name = ?4 AND last_seq = ?5",
            params![
                i64::from(target_version),
                next_text,
                now_secs(),
                name,
                last_seq
            ],
        )
        .map_err(|error| sqlite("updating migrated projection", error))?;
        tx.commit()
            .map_err(|error| sqlite("committing projection migration", error))?;
        Ok(true)
    }
}

fn meta_seq(connection: &Connection, key: &str) -> AppResult<i64> {
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM company_orchestration_meta WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| sqlite("reading orchestration metadata", error))?;
    Ok(value.and_then(|text| text.parse::<i64>().ok()).unwrap_or(0))
}

type StoredEventRow = rusqlite::Result<AppResult<StoredEvent>>;
type OutboxRow = rusqlite::Result<AppResult<OutboxEffect>>;

fn stored_event_row(row: &rusqlite::Row<'_>) -> StoredEventRow {
    let seq: i64 = row.get(0)?;
    let event_id: String = row.get(1)?;
    let kind: String = row.get(2)?;
    let entity_id: String = row.get(3)?;
    let schema_version: i64 = row.get(4)?;
    let payload_text: String = row.get(5)?;
    let created_at: i64 = row.get(6)?;
    Ok((|| {
        let payload: Value = serde_json::from_str(&payload_text).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("invalid persisted company event payload: {error}"),
            )
        })?;
        Ok(StoredEvent {
            seq,
            event_id,
            event: CompanyEvent {
                kind,
                entity_id,
                schema_version: u32::try_from(schema_version.max(0)).unwrap_or(0),
                payload,
            },
            created_at,
        })
    })())
}

fn outbox_effect_row(row: &rusqlite::Row<'_>) -> OutboxRow {
    let id: i64 = row.get(0)?;
    let effect_id: String = row.get(1)?;
    let lane: String = row.get(2)?;
    let kind: String = row.get(3)?;
    let schema_version: i64 = row.get(4)?;
    let payload_text: String = row.get(5)?;
    let status: String = row.get(6)?;
    let attempts: i64 = row.get(7)?;
    let owner: Option<String> = row.get(8)?;
    let owner_pid: Option<i64> = row.get(9)?;
    let lease_until: Option<i64> = row.get(10)?;
    let last_error: Option<String> = row.get(11)?;
    let priority: i64 = row.get(12)?;
    let created_at: i64 = row.get(13)?;
    let updated_at: i64 = row.get(14)?;
    Ok((|| {
        let payload: Value = serde_json::from_str(&payload_text).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("invalid persisted outbox payload: {error}"),
            )
        })?;
        Ok(OutboxEffect {
            id,
            effect_id,
            lane,
            kind,
            schema_version: u32::try_from(schema_version.max(0)).unwrap_or(0),
            payload,
            status,
            attempts: u32::try_from(attempts.max(0)).unwrap_or(0),
            owner,
            owner_pid,
            lease_until,
            last_error,
            priority: u8::try_from(priority.clamp(0, 255)).unwrap_or(1),
            created_at,
            updated_at,
        })
    })())
}

fn read_effect_by_id(connection: &Connection, id: i64) -> AppResult<OutboxEffect> {
    connection
        .query_row(
            "SELECT id, effect_id, lane, kind, schema_version, payload, status, attempts,
                    owner, owner_pid, lease_until, last_error, priority, created_at, updated_at
             FROM company_outbox WHERE id = ?1",
            params![id],
            outbox_effect_row,
        )
        .map_err(|error| sqlite("reading claimed outbox effect", error))?
}
