//! Durable company orchestration primitives: versioned event log, projections,
//! command receipts and outbox worker lanes.
//!
//! Domain tables, events, projections, receipts and outbox rows are written in
//! one SQLite transaction before callers notify anybody. Workers claim effects
//! by lane so one employee's turn stays ordered while a stuck turn does not
//! block other employees.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use pg_error::{AppError, AppResult, ErrorCode};
use rusqlite::{Connection, OptionalExtension, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::company_workbench::sqlite::error::sqlite;

mod store;
pub use store::DurableOrchestrator;

pub const CURRENT_EVENT_VERSION: u32 = 1;
pub const CURRENT_PROJECTION_VERSION: u32 = 1;
pub const MAX_EFFECT_ATTEMPTS: u32 = 5;
pub const DEFAULT_LEASE_SECS: i64 = 120;
pub const DEFAULT_EVENT_RETENTION: usize = 5_000;
pub const MESSAGE_BOARD_PROJECTION: &str = "message_board";
pub const TASK_BOARD_PROJECTION: &str = "task_board";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    payload TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_company_events_entity
    ON company_events(entity_id, seq);
CREATE TABLE IF NOT EXISTS company_projections (
    name TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL,
    last_seq INTEGER NOT NULL,
    state TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS company_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    effect_id TEXT NOT NULL UNIQUE,
    lane TEXT NOT NULL,
    kind TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    payload TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    owner TEXT,
    owner_pid INTEGER,
    lease_until INTEGER,
    last_error TEXT,
    priority INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_company_outbox_lane
    ON company_outbox(lane, status, id);
CREATE INDEX IF NOT EXISTS idx_company_outbox_status
    ON company_outbox(status, priority, id);
CREATE TABLE IF NOT EXISTS company_receipts (
    key TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    result TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS company_orchestration_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

fn default_event_version() -> u32 {
    CURRENT_EVENT_VERSION
}

/// One durable domain event written to `company_events`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompanyEvent {
    pub kind: String,
    pub entity_id: String,
    #[serde(default = "default_event_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub payload: Value,
}

impl CompanyEvent {
    pub fn new(kind: impl Into<String>, entity_id: impl Into<String>, payload: Value) -> Self {
        Self {
            kind: kind.into(),
            entity_id: entity_id.into(),
            schema_version: CURRENT_EVENT_VERSION,
            payload,
        }
    }

    pub fn with_version(mut self, schema_version: u32) -> Self {
        self.schema_version = schema_version;
        self
    }

    /// Decode the payload with the version bound to this event. Older versions
    /// remain decodable through serde defaults; unknown newer versions fail.
    pub fn decode_payload<T: DeserializeOwned>(&self) -> AppResult<T> {
        if self.schema_version > CURRENT_EVENT_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "company event {} schema version {} is newer than supported {}",
                    self.kind, self.schema_version, CURRENT_EVENT_VERSION
                ),
            ));
        }
        serde_json::from_value(self.payload.clone()).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("invalid company event {} payload: {error}", self.kind),
            )
            .with_field("kind", self.kind.clone())
        })
    }
}

/// Committed event as read back from the log.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredEvent {
    pub seq: i64,
    pub event_id: String,
    pub event: CompanyEvent,
    pub created_at: i64,
}

/// Outbox effect to enqueue with an event batch.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingEffect {
    pub effect_id: String,
    pub lane: String,
    pub kind: String,
    pub schema_version: u32,
    pub priority: u8,
    pub payload: Value,
}

impl PendingEffect {
    pub fn new(
        effect_id: impl Into<String>,
        lane: impl Into<String>,
        kind: impl Into<String>,
        payload: Value,
    ) -> Self {
        Self {
            effect_id: effect_id.into(),
            lane: lane.into(),
            kind: kind.into(),
            schema_version: CURRENT_EVENT_VERSION,
            priority: 1,
            payload,
        }
    }

    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }
}

/// Projection snapshot persisted alongside the events that produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingProjection {
    pub name: String,
    pub schema_version: u32,
    pub state: Value,
}

impl PendingProjection {
    pub fn new(name: impl Into<String>, state: Value) -> Self {
        Self {
            name: name.into(),
            schema_version: CURRENT_PROJECTION_VERSION,
            state,
        }
    }
}

/// Idempotency receipt committed with a command batch.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingReceipt {
    pub key: String,
    pub kind: String,
    pub result: Value,
}

impl PendingReceipt {
    pub fn new(key: impl Into<String>, kind: impl Into<String>, result: Value) -> Self {
        Self {
            key: key.into(),
            kind: kind.into(),
            result,
        }
    }
}

/// Everything committed in one SQLite transaction.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommitBatch {
    pub events: Vec<CompanyEvent>,
    pub effects: Vec<PendingEffect>,
    pub projections: Vec<PendingProjection>,
    pub receipt: Option<PendingReceipt>,
}

impl CommitBatch {
    pub fn event(mut self, event: CompanyEvent) -> Self {
        self.events.push(event);
        self
    }

    pub fn effect(mut self, effect: PendingEffect) -> Self {
        self.effects.push(effect);
        self
    }

    pub fn projection(mut self, projection: PendingProjection) -> Self {
        self.projections.push(projection);
        self
    }

    pub fn receipt(mut self, receipt: PendingReceipt) -> Self {
        self.receipt = Some(receipt);
        self
    }
}

/// Result of committing a batch.
#[derive(Debug, Clone, PartialEq)]
pub enum CommitOutcome {
    Committed { seqs: Vec<i64> },
    AlreadyApplied { result: Value },
}

/// Result of failing an in-flight effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectFailure {
    Requeued,
    Failed,
}

/// Result of pruning the bounded event log behind projection checkpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneOutcome {
    pub deleted: usize,
    pub pruned_through_seq: i64,
}

/// Persisted projection read back from `company_projections`.
#[derive(Debug, Clone, PartialEq)]
pub struct PersistedProjection {
    pub name: String,
    pub schema_version: u32,
    pub last_seq: i64,
    pub state: Value,
    pub updated_at: i64,
}

impl PersistedProjection {
    pub fn decode<T: DeserializeOwned>(&self) -> AppResult<T> {
        if self.schema_version > CURRENT_PROJECTION_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "company projection {} schema version {} is newer than supported {}",
                    self.name, self.schema_version, CURRENT_PROJECTION_VERSION
                ),
            ));
        }
        serde_json::from_value(self.state.clone()).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("invalid company projection {}: {error}", self.name),
            )
        })
    }
}

/// Outbox effect as read back from `company_outbox`.
#[derive(Debug, Clone, PartialEq)]
pub struct OutboxEffect {
    pub id: i64,
    pub effect_id: String,
    pub lane: String,
    pub kind: String,
    pub schema_version: u32,
    pub payload: Value,
    pub status: String,
    pub attempts: u32,
    pub owner: Option<String>,
    pub owner_pid: Option<i64>,
    pub lease_until: Option<i64>,
    pub last_error: Option<String>,
    pub priority: u8,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Task summary persisted in the `task_board` projection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskBoardEntry {
    pub task_id: String,
    pub title: String,
    pub status: String,
    pub priority: String,
    #[serde(default)]
    pub assignee_id: Option<String>,
    #[serde(default)]
    pub department_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub revision: u64,
}

/// Current unix time in seconds.
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

pub(super) fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

fn new_event_id(now: i64) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!(
        "evt-{now}-{}-{}-{nanos}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Create orchestration tables on an existing company database connection.
pub(crate) fn init_schema(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(SCHEMA)
        .map_err(|error| sqlite("initializing orchestration schema", error))
}

/// Commit events, effects, projections and an optional receipt using the
/// caller's transaction/connection. Callers own the surrounding transaction and
/// commit it before notifying observers.
pub(crate) fn commit_in(
    connection: &Connection,
    batch: &CommitBatch,
    now: i64,
) -> AppResult<CommitOutcome> {
    if let Some(receipt) = &batch.receipt {
        let existing: Option<String> = connection
            .query_row(
                "SELECT result FROM company_receipts WHERE key = ?1",
                params![receipt.key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| sqlite("reading command receipt", error))?;
        if let Some(result) = existing {
            let result = serde_json::from_str(&result).unwrap_or(Value::String(result));
            return Ok(CommitOutcome::AlreadyApplied { result });
        }
    }
    let mut seqs = Vec::with_capacity(batch.events.len());
    for event in &batch.events {
        if event.schema_version > CURRENT_EVENT_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "company event {} schema version {} is newer than supported {}",
                    event.kind, event.schema_version, CURRENT_EVENT_VERSION
                ),
            ));
        }
        let payload = serde_json::to_string(&event.payload).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("failed to encode company event: {error}"),
            )
        })?;
        let event_id = new_event_id(now);
        connection
            .execute(
                "INSERT INTO company_events(event_id, kind, entity_id, schema_version, payload, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    event_id,
                    event.kind,
                    event.entity_id,
                    i64::from(event.schema_version),
                    payload,
                    now
                ],
            )
            .map_err(|error| sqlite("inserting company event", error))?;
        seqs.push(connection.last_insert_rowid());
    }
    if let Some(receipt) = &batch.receipt {
        let result = serde_json::to_string(&receipt.result).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("failed to encode command receipt: {error}"),
            )
        })?;
        connection
            .execute(
                "INSERT INTO company_receipts(key, kind, result, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![receipt.key, receipt.kind, result, now],
            )
            .map_err(|error| sqlite("inserting command receipt", error))?;
    }
    for effect in &batch.effects {
        if effect.schema_version > CURRENT_EVENT_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "company effect {} schema version {} is newer than supported {}",
                    effect.kind, effect.schema_version, CURRENT_EVENT_VERSION
                ),
            ));
        }
        let payload = serde_json::to_string(&effect.payload).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("failed to encode outbox effect: {error}"),
            )
        })?;
        connection
            .execute(
                "INSERT INTO company_outbox
                    (effect_id, lane, kind, schema_version, payload, status, attempts,
                     owner, owner_pid, lease_until, last_error, priority, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'pending', 0, NULL, NULL, NULL, NULL, ?6, ?7, ?7)
                 ON CONFLICT(effect_id) DO UPDATE SET
                    lane = excluded.lane,
                    kind = excluded.kind,
                    schema_version = excluded.schema_version,
                    payload = excluded.payload,
                    status = 'pending',
                    attempts = 0,
                    owner = NULL,
                    owner_pid = NULL,
                    lease_until = NULL,
                    last_error = NULL,
                    priority = excluded.priority,
                    updated_at = excluded.updated_at
                 WHERE company_outbox.status NOT IN ('pending', 'in_flight')",
                params![
                    effect.effect_id,
                    effect.lane,
                    effect.kind,
                    i64::from(effect.schema_version),
                    payload,
                    i64::from(effect.priority),
                    now
                ],
            )
            .map_err(|error| sqlite("inserting outbox effect", error))?;
    }
    let inserted_last_seq = seqs.last().copied();
    for projection in &batch.projections {
        if projection.schema_version > CURRENT_PROJECTION_VERSION {
            return Err(AppError::new(
                ErrorCode::ProjectVersionUnsupported,
                format!(
                    "company projection {} schema version {} is newer than supported {}",
                    projection.name, projection.schema_version, CURRENT_PROJECTION_VERSION
                ),
            ));
        }
        let existing_last: Option<i64> = connection
            .query_row(
                "SELECT last_seq FROM company_projections WHERE name = ?1",
                params![projection.name],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| sqlite("reading projection sequence", error))?;
        let last_seq = inserted_last_seq.or(existing_last).unwrap_or(0);
        let state = serde_json::to_string(&projection.state).map_err(|error| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("failed to encode company projection: {error}"),
            )
        })?;
        connection
            .execute(
                "INSERT INTO company_projections(name, schema_version, last_seq, state, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(name) DO UPDATE SET
                    schema_version = excluded.schema_version,
                    last_seq = excluded.last_seq,
                    state = excluded.state,
                    updated_at = excluded.updated_at",
                params![
                    projection.name,
                    i64::from(projection.schema_version),
                    last_seq,
                    state,
                    now
                ],
            )
            .map_err(|error| sqlite("inserting company projection", error))?;
    }
    Ok(CommitOutcome::Committed { seqs })
}

/// Compute the `message_board` projection state from delivery rows.
pub(crate) fn message_board_state(connection: &Connection) -> AppResult<Value> {
    let mut counts = serde_json::Map::new();
    for status in [
        "queued",
        "processing",
        "replied",
        "delivered",
        "failed",
        "cancelled",
    ] {
        counts.insert(status.to_owned(), json!(0));
    }
    let mut statement = connection
        .prepare("SELECT status, COUNT(*) FROM company_message_deliveries GROUP BY status")
        .map_err(|error| sqlite("preparing message projection", error))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|error| sqlite("querying message projection", error))?;
    for row in rows {
        let (status, count) = row.map_err(|error| sqlite("reading message projection", error))?;
        counts.insert(status, json!(count));
    }
    Ok(json!({ "counts": counts }))
}

/// Compute the `task_board` projection state from task summaries.
pub(crate) fn task_board_state(tasks: &[TaskBoardEntry]) -> Value {
    let mut counts = serde_json::Map::new();
    for status in [
        "proposed",
        "ready",
        "in_progress",
        "awaiting_document_review",
        "completed",
        "blocked",
        "cancelled",
    ] {
        counts.insert(status.to_owned(), json!(0));
    }
    for task in tasks {
        let entry = counts
            .entry(task.status.clone())
            .or_insert_with(|| json!(0));
        let current = entry.as_i64().unwrap_or(0);
        *entry = json!(current + 1);
    }
    json!({ "counts": counts, "tasks": tasks })
}
