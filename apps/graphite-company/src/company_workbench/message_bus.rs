//! Persistent employee message bus stored in `agent_company.db`.
//!
//! Messages and per-recipient deliveries are written before delivery starts.
//! Delivery itself is delegated to a host-provided [`PeerDelivery`] so this
//! domain layer never depends on GPUI or concrete model adapters.

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use pg_error::{AppError, AppResult, ErrorCode};
use rusqlite::{Connection, OptionalExtension, params};

use super::permission_policy::{OrganizationPolicy, effective_capabilities};
use super::permissions::{
    CompanyPermissions, DEFAULT_LEVEL, LEVEL_BOSS, LEVEL_DEPARTMENT_HEAD, capabilities,
};
use crate::company_workbench::sqlite::error::sqlite;

mod auto_turns;
mod events;
mod query;
mod schema;
pub use auto_turns::reset_employee_auto_turns;
use schema::SCHEMA;

pub const MAX_BODY_CHARS: usize = 8_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRecord {
    pub recipient_employee_id: String,
    pub status: String,
    pub error: Option<String>,
    pub created_at: i64,
    pub delivered_at: Option<i64>,
    pub completed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRecord {
    pub message_id: i64,
    pub thread_id: i64,
    pub reply_to_id: Option<i64>,
    pub reply_to_sender_id: Option<String>,
    pub sender_employee_id: String,
    pub body: String,
    pub task_id: Option<String>,
    /// Resolved by display callers; never persisted in the message row.
    pub task_title: Option<String>,
    pub task_status: Option<String>,
    pub created_at: i64,
    pub deliveries: Vec<DeliveryRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentMessage {
    pub message_id: i64,
    pub thread_id: i64,
    pub recipient_employee_id: String,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryMessage {
    pub message_id: i64,
    pub thread_id: i64,
    pub sender_employee_id: String,
    pub recipient_employee_id: String,
    pub body: String,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedDelivery {
    pub message_id: i64,
    pub thread_id: i64,
    pub sender_employee_id: String,
    pub recipient_employee_id: String,
    pub body: String,
    pub task_id: Option<String>,
    pub priority: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerTurnRequest {
    pub message_id: i64,
    pub thread_id: i64,
    pub sender_employee_id: String,
    pub sender_name: String,
    pub recipient_employee_id: String,
    pub recipient_name: String,
    pub body: String,
    pub task_id: Option<String>,
}

pub trait PeerDelivery: Send + Sync {
    /// Run one recipient employee turn and return the final reply text.
    fn deliver(&self, request: PeerTurnRequest) -> Result<String, String>;
}

pub type SharedPeerDelivery = Arc<dyn PeerDelivery>;

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message.into())
}

fn denied(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::PermissionDenied, message.into())
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

pub fn validate_body(body: &str) -> AppResult<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(invalid("消息正文不能为空"));
    }
    if trimmed.chars().count() > MAX_BODY_CHARS {
        return Err(invalid(format!("消息正文不能超过 {MAX_BODY_CHARS} 字符")));
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(invalid("消息正文包含不支持的控制字符"));
    }
    Ok(trimmed.to_owned())
}

fn is_department_head(permissions: &CompanyPermissions, id: &str) -> AppResult<bool> {
    let level = permissions.employee_level(id)?.unwrap_or(DEFAULT_LEVEL);
    Ok(level >= LEVEL_DEPARTMENT_HEAD)
}

/// Policy A: who may send a direct message to whom.
pub fn authorize_direct_message(
    permissions: &CompanyPermissions,
    org: &OrganizationPolicy,
    actor: &str,
    recipient: &str,
) -> AppResult<()> {
    if actor == recipient {
        return Err(invalid("不能给自己发送消息"));
    }
    if org.member(actor).is_none() || org.member(recipient).is_none() {
        return Err(invalid("发送方或接收方不是在职员工"));
    }
    let actor_level = permissions.employee_level(actor)?.unwrap_or(DEFAULT_LEVEL);
    let recipient_level = permissions
        .employee_level(recipient)?
        .unwrap_or(DEFAULT_LEVEL);
    if actor_level >= LEVEL_BOSS || recipient_level >= LEVEL_BOSS {
        return Ok(());
    }
    if is_department_head(permissions, actor)? && is_department_head(permissions, recipient)? {
        return Ok(());
    }
    if org.is_department_supervisor_of(permissions, actor, recipient)?
        || org.is_department_supervisor_of(permissions, recipient, actor)?
    {
        return Ok(());
    }
    let actor_dept = org.member(actor).and_then(|member| member.department_id);
    let recipient_dept = org
        .member(recipient)
        .and_then(|member| member.department_id);
    if actor_dept.is_some() && actor_dept == recipient_dept {
        return Ok(());
    }
    if let (Some(actor_dept), Some(recipient_dept)) = (actor_dept, recipient_dept) {
        if is_department_head(permissions, actor)?
            && org.department_chain(recipient_dept).contains(&actor_dept)
        {
            return Ok(());
        }
        if is_department_head(permissions, recipient)?
            && org.department_chain(actor_dept).contains(&recipient_dept)
        {
            return Ok(());
        }
    }
    let direct_manager = org
        .member(recipient)
        .and_then(|member| member.manager_id.as_deref())
        == Some(actor);
    let direct_report = org
        .member(actor)
        .and_then(|member| member.manager_id.as_deref())
        == Some(recipient);
    if direct_manager || direct_report {
        return Ok(());
    }
    let cross = effective_capabilities(permissions, org, actor)?;
    if cross.contains(capabilities::MESSAGE_CROSS_DEPARTMENT) {
        return Ok(());
    }
    Err(denied(
        "跨部门员工消息需要显式授权 company.message.cross_department",
    ))
}

/// SQLite-backed persistent message store.
pub struct MessageBus {
    connection: Connection,
}

impl MessageBus {
    pub fn open(path: &Path) -> AppResult<Self> {
        let connection =
            Connection::open(path).map_err(|error| sqlite("opening message bus", error))?;
        Self::from_connection(connection)
    }

    pub fn in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory()
            .map_err(|error| sqlite("opening in-memory message bus", error))?;
        Self::from_connection(connection)
    }

    pub fn from_connection(connection: Connection) -> AppResult<Self> {
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(|error| sqlite("configuring message bus", error))?;
        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| sqlite("configuring message bus timeout", error))?;
        connection
            .execute_batch(SCHEMA)
            .map_err(|error| sqlite("initializing message bus schema", error))?;
        crate::company_workbench::orchestration::init_schema(&connection)?;
        Ok(Self { connection })
    }

    pub fn create_direct(
        &mut self,
        sender_employee_id: &str,
        recipient_employee_id: &str,
        body: &str,
        task_id: Option<&str>,
    ) -> AppResult<SentMessage> {
        let task_id = task_id.map(str::trim).filter(|value| !value.is_empty());
        self.create_many(
            sender_employee_id,
            &[recipient_employee_id.to_owned()],
            body,
            task_id,
            1,
        )
        .map(|(message_id, thread_id, _)| SentMessage {
            message_id,
            thread_id,
            recipient_employee_id: recipient_employee_id.to_owned(),
            task_id: task_id.map(str::to_owned),
        })
    }

    /// Create one message row with one queued delivery per recipient.
    pub fn create_many(
        &mut self,
        sender_employee_id: &str,
        recipients: &[String],
        body: &str,
        task_id: Option<&str>,
        priority: u8,
    ) -> AppResult<(i64, i64, Vec<String>)> {
        if recipients.is_empty() {
            return Err(invalid("至少需要一个收件人"));
        }
        let body = validate_body(body)?;
        let task_id = task_id.map(str::trim).filter(|value| !value.is_empty());
        let created = now();
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting message insert", error))?;
        tx.execute(
            "INSERT INTO company_messages(thread_id, reply_to_id, sender_employee_id, body, task_id, created_at)
             VALUES (0, NULL, ?1, ?2, ?3, ?4)",
            params![sender_employee_id, body, task_id, created],
        )
        .map_err(|error| sqlite("inserting message", error))?;
        let message_id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE company_messages SET thread_id = ?1 WHERE id = ?1",
            params![message_id],
        )
        .map_err(|error| sqlite("setting message thread", error))?;
        for recipient in recipients {
            tx.execute(
                "INSERT INTO company_message_deliveries
                    (message_id, recipient_employee_id, status, error, created_at, priority)
                 VALUES (?1, ?2, 'queued', NULL, ?3, ?4)",
                params![message_id, recipient, created, i64::from(priority)],
            )
            .map_err(|error| sqlite("inserting message delivery", error))?;
        }
        events::commit_created(
            &tx,
            message_id,
            message_id,
            sender_employee_id,
            recipients,
            task_id,
            priority,
            created,
        )?;
        tx.commit()
            .map_err(|error| sqlite("committing message insert", error))?;
        Ok((message_id, message_id, recipients.to_vec()))
    }

    pub fn latest_message_id(&self) -> AppResult<i64> {
        self.connection
            .query_row(
                "SELECT COALESCE(MAX(id), 0) FROM company_messages",
                [],
                |row| row.get(0),
            )
            .map_err(|error| sqlite("reading latest message id", error))
    }

    pub fn queued_deliveries(&self, limit: usize) -> AppResult<Vec<QueuedDelivery>> {
        let limit = i64::try_from(limit.clamp(1, 256)).unwrap_or(256);
        let mut statement = self
            .connection
            .prepare(
                "SELECT m.id, m.thread_id, m.sender_employee_id, d.recipient_employee_id,
                        m.body, d.priority, m.task_id
                 FROM company_message_deliveries d
                 JOIN company_messages m ON m.id = d.message_id
                 WHERE d.status = 'queued'
                 ORDER BY d.priority ASC, m.id ASC, d.recipient_employee_id ASC
                 LIMIT ?1",
            )
            .map_err(|error| sqlite("preparing queued deliveries", error))?;
        let rows = statement
            .query_map(params![limit], |row| {
                Ok(QueuedDelivery {
                    message_id: row.get(0)?,
                    thread_id: row.get(1)?,
                    sender_employee_id: row.get(2)?,
                    recipient_employee_id: row.get(3)?,
                    body: row.get(4)?,
                    priority: row.get::<_, i64>(5)?.clamp(0, 255) as u8,
                    task_id: row.get(6)?,
                })
            })
            .map_err(|error| sqlite("querying queued deliveries", error))?;
        let mut deliveries = Vec::new();
        for row in rows {
            deliveries.push(row.map_err(|error| sqlite("reading queued delivery", error))?);
        }
        Ok(deliveries)
    }

    pub fn requeue_processing(&self, message_id: i64, recipient: &str) -> AppResult<()> {
        let now = now();
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|error| sqlite("starting requeue transaction", error))?;
        let changed = tx
            .execute(
                "UPDATE company_message_deliveries
                 SET status = 'queued', error = NULL, delivered_at = NULL, completed_at = NULL
                 WHERE message_id = ?1 AND recipient_employee_id = ?2 AND status = 'processing'",
                params![message_id, recipient],
            )
            .map_err(|error| sqlite("requeuing processing delivery", error))?;
        if changed > 0 {
            events::commit_requeued(&tx, message_id, recipient, now)?;
        }
        tx.commit()
            .map_err(|error| sqlite("committing requeue", error))?;
        Ok(())
    }

    pub fn delivery_job(
        &self,
        message_id: i64,
        recipient: &str,
    ) -> AppResult<Option<(QueuedDelivery, String)>> {
        events::delivery_job(&self.connection, message_id, recipient)
    }

    pub fn unread_counts(&self) -> AppResult<std::collections::HashMap<String, usize>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT recipient_employee_id, COUNT(*)
                 FROM company_message_deliveries
                 WHERE read_at IS NULL
                   AND status IN ('processing', 'replied', 'delivered')
                 GROUP BY recipient_employee_id",
            )
            .map_err(|error| sqlite("preparing unread counts", error))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|error| sqlite("querying unread counts", error))?;
        let mut counts = std::collections::HashMap::new();
        for row in rows {
            let (employee_id, count) =
                row.map_err(|error| sqlite("reading unread count", error))?;
            counts.insert(employee_id, usize::try_from(count).unwrap_or(0));
        }
        Ok(counts)
    }

    pub fn mark_read(&self, employee_id: &str) -> AppResult<usize> {
        let changed = self
            .connection
            .execute(
                "UPDATE company_message_deliveries
                 SET read_at = ?1
                 WHERE recipient_employee_id = ?2
                   AND read_at IS NULL
                   AND status != 'queued'",
                params![now(), employee_id],
            )
            .map_err(|error| sqlite("marking messages read", error))?;
        Ok(changed)
    }

    pub fn mark_processing(&self, message_id: i64, recipient: &str) -> AppResult<()> {
        let now = now();
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|error| sqlite("starting processing transaction", error))?;
        let changed = tx
            .execute(
                "UPDATE company_message_deliveries
                 SET status = 'processing', error = NULL, delivered_at = ?1, completed_at = NULL
                 WHERE message_id = ?2 AND recipient_employee_id = ?3",
                params![now, message_id, recipient],
            )
            .map_err(|error| sqlite("marking message processing", error))?;
        if changed != 1 {
            return Err(invalid("消息投递记录不存在"));
        }
        events::commit_processing(&tx, message_id, recipient, now)?;
        tx.commit()
            .map_err(|error| sqlite("committing message processing", error))?;
        Ok(())
    }

    pub fn complete_reply(
        &mut self,
        message_id: i64,
        recipient_employee_id: &str,
        reply_body: &str,
    ) -> AppResult<i64> {
        let trimmed = reply_body.trim();
        if trimmed.is_empty() {
            return Err(invalid("回复正文不能为空"));
        }
        let reply_body: String = trimmed.chars().take(MAX_BODY_CHARS).collect();
        let completed = now();
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting message reply transaction", error))?;
        let original: Option<(i64, String)> = tx
            .query_row(
                "SELECT thread_id, sender_employee_id FROM company_messages WHERE id = ?1",
                params![message_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| sqlite("reading replied message", error))?;
        let Some((thread_id, sender_employee_id)) = original else {
            return Err(invalid("原消息不存在"));
        };
        let changed = tx
            .execute(
                "UPDATE company_message_deliveries
                 SET status = 'replied', error = NULL, completed_at = ?1
                 WHERE message_id = ?2 AND recipient_employee_id = ?3",
                params![completed, message_id, recipient_employee_id],
            )
            .map_err(|error| sqlite("updating replied delivery", error))?;
        if changed != 1 {
            return Err(invalid("消息投递记录不存在"));
        }
        tx.execute(
            "INSERT INTO company_messages(thread_id, reply_to_id, sender_employee_id, body, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![thread_id, message_id, recipient_employee_id, reply_body, completed],
        )
        .map_err(|error| sqlite("inserting message reply", error))?;
        let reply_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO company_message_deliveries
                (message_id, recipient_employee_id, status, error, created_at, delivered_at, completed_at)
             VALUES (?1, ?2, 'delivered', NULL, ?3, ?3, ?3)",
            params![reply_id, sender_employee_id, completed],
        )
        .map_err(|error| sqlite("inserting reply delivery", error))?;
        events::commit_replied(
            &tx,
            message_id,
            recipient_employee_id,
            reply_id,
            thread_id,
            completed,
        )?;
        tx.commit()
            .map_err(|error| sqlite("committing message reply", error))?;
        Ok(reply_id)
    }

    pub fn mark_failed(&self, message_id: i64, recipient: &str, error: &str) -> AppResult<()> {
        let error: String = error.chars().take(500).collect();
        let now = now();
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|error| sqlite("starting failure transaction", error))?;
        let changed = tx
            .execute(
                "UPDATE company_message_deliveries
                 SET status = 'failed', error = ?1, completed_at = ?2
                 WHERE message_id = ?3 AND recipient_employee_id = ?4",
                params![error, now, message_id, recipient],
            )
            .map_err(|error| sqlite("marking message failed", error))?;
        if changed != 1 {
            return Err(invalid("消息投递记录不存在"));
        }
        events::commit_failed(&tx, message_id, recipient, &error, now)?;
        tx.commit()
            .map_err(|error| sqlite("committing message failure", error))?;
        Ok(())
    }

    pub fn mark_cancelled(&self, message_id: i64, recipient: &str) -> AppResult<()> {
        let now = now();
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|error| sqlite("starting cancellation transaction", error))?;
        let changed = tx
            .execute(
                "UPDATE company_message_deliveries
                 SET status = 'cancelled', error = NULL, completed_at = ?1
                 WHERE message_id = ?2 AND recipient_employee_id = ?3",
                params![now, message_id, recipient],
            )
            .map_err(|error| sqlite("marking message cancelled", error))?;
        if changed != 1 {
            return Err(invalid("消息投递记录不存在"));
        }
        events::commit_cancelled(&tx, message_id, recipient, now)?;
        tx.commit()
            .map_err(|error| sqlite("committing message cancellation", error))?;
        Ok(())
    }

    pub fn retry_candidate(&self, message_id: i64, actor: &str) -> AppResult<RetryMessage> {
        let message: Option<(i64, i64, String, String, Option<String>)> = self
            .connection
            .query_row(
                "SELECT thread_id, id, sender_employee_id, body, task_id FROM company_messages WHERE id = ?1",
                params![message_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .optional()
            .map_err(|error| sqlite("reading retry message", error))?;
        let Some((thread_id, message_id, sender, body, task_id)) = message else {
            return Err(invalid("消息不存在"));
        };
        if sender != actor {
            return Err(denied("只能重试自己发送的消息"));
        }
        let recipient: Option<String> = self
            .connection
            .query_row(
                "SELECT recipient_employee_id FROM company_message_deliveries
                 WHERE message_id = ?1 AND status IN ('failed', 'cancelled') ORDER BY recipient_employee_id LIMIT 1",
                params![message_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| sqlite("reading failed delivery", error))?;
        let Some(recipient) = recipient else {
            return Err(invalid("只能重试已失败或已取消的投递"));
        };
        Ok(RetryMessage {
            message_id,
            thread_id,
            sender_employee_id: sender,
            recipient_employee_id: recipient,
            body,
            task_id,
        })
    }

    pub fn reset_for_retry(&mut self, message_id: i64, recipient: &str) -> AppResult<()> {
        let now = now();
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|error| sqlite("starting retry transaction", error))?;
        let changed = tx
            .execute(
                "UPDATE company_message_deliveries
                 SET status = 'queued', error = NULL, delivered_at = NULL, completed_at = NULL
                 WHERE message_id = ?1 AND recipient_employee_id = ?2 AND status IN ('failed', 'cancelled')",
                params![message_id, recipient],
            )
            .map_err(|error| sqlite("resetting failed delivery", error))?;
        if changed != 1 {
            return Err(invalid("只能重试已失败或已取消的投递"));
        }
        let info: Option<(i64, String, Option<String>)> = tx
            .query_row(
                "SELECT thread_id, sender_employee_id, task_id FROM company_messages WHERE id = ?1",
                params![message_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| sqlite("reading retry message", error))?;
        if let Some((thread_id, sender_employee_id, task_id)) = info {
            let priority = events::delivery_priority(&tx, message_id, recipient)?;
            events::commit_retry_queued(
                &tx,
                message_id,
                thread_id,
                &sender_employee_id,
                recipient,
                task_id.as_deref(),
                priority,
                now,
            )?;
        }
        tx.commit()
            .map_err(|error| sqlite("committing retry reset", error))?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "message_bus_tests.rs"]
mod tests;
