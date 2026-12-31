//! Durable event, projection and outbox writes for message delivery transitions.

use pg_error::AppResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;

use crate::company_workbench::orchestration::{
    CommitBatch, CompanyEvent, MESSAGE_BOARD_PROJECTION, PendingEffect, PendingProjection,
    commit_in, message_board_state,
};
use crate::company_workbench::sqlite::error::sqlite;

use super::QueuedDelivery;

const DELIVER_KIND: &str = "message.deliver";

fn effect_id(message_id: i64, recipient: &str) -> String {
    format!("message:{message_id}:{recipient}")
}

fn commit(
    connection: &Connection,
    events: Vec<CompanyEvent>,
    effects: Vec<PendingEffect>,
    now: i64,
) -> AppResult<()> {
    let state = message_board_state(connection)?;
    let batch = CommitBatch {
        events,
        effects,
        projections: vec![PendingProjection::new(MESSAGE_BOARD_PROJECTION, state)],
        receipt: None,
    };
    commit_in(connection, &batch, now)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn commit_created(
    connection: &Connection,
    message_id: i64,
    thread_id: i64,
    sender_employee_id: &str,
    recipients: &[String],
    task_id: Option<&str>,
    priority: u8,
    now: i64,
) -> AppResult<()> {
    let mut events = Vec::with_capacity(recipients.len());
    let mut effects = Vec::with_capacity(recipients.len());
    for recipient in recipients {
        events.push(CompanyEvent::new(
            "message.queued",
            recipient.clone(),
            json!({
                "message_id": message_id,
                "thread_id": thread_id,
                "sender_employee_id": sender_employee_id,
                "recipient_employee_id": recipient,
                "task_id": task_id,
                "priority": priority,
                "retry": false,
            }),
        ));
        effects.push(
            PendingEffect::new(
                effect_id(message_id, recipient),
                recipient.clone(),
                DELIVER_KIND,
                json!({ "message_id": message_id, "recipient_employee_id": recipient }),
            )
            .with_priority(priority),
        );
    }
    commit(connection, events, effects, now)
}

pub(super) fn commit_processing(
    connection: &Connection,
    message_id: i64,
    recipient: &str,
    now: i64,
) -> AppResult<()> {
    commit(
        connection,
        vec![CompanyEvent::new(
            "message.processing",
            recipient,
            json!({ "message_id": message_id, "recipient_employee_id": recipient }),
        )],
        Vec::new(),
        now,
    )
}

pub(super) fn commit_replied(
    connection: &Connection,
    message_id: i64,
    recipient: &str,
    reply_id: i64,
    thread_id: i64,
    now: i64,
) -> AppResult<()> {
    commit(
        connection,
        vec![CompanyEvent::new(
            "message.replied",
            recipient,
            json!({
                "message_id": message_id,
                "recipient_employee_id": recipient,
                "reply_id": reply_id,
                "thread_id": thread_id,
            }),
        )],
        Vec::new(),
        now,
    )
}

pub(super) fn commit_failed(
    connection: &Connection,
    message_id: i64,
    recipient: &str,
    error: &str,
    now: i64,
) -> AppResult<()> {
    commit(
        connection,
        vec![CompanyEvent::new(
            "message.failed",
            recipient,
            json!({
                "message_id": message_id,
                "recipient_employee_id": recipient,
                "error": error,
            }),
        )],
        Vec::new(),
        now,
    )
}

pub(super) fn commit_cancelled(
    connection: &Connection,
    message_id: i64,
    recipient: &str,
    now: i64,
) -> AppResult<()> {
    commit(
        connection,
        vec![CompanyEvent::new(
            "message.cancelled",
            recipient,
            json!({ "message_id": message_id, "recipient_employee_id": recipient }),
        )],
        Vec::new(),
        now,
    )
}

pub(super) fn commit_requeued(
    connection: &Connection,
    message_id: i64,
    recipient: &str,
    now: i64,
) -> AppResult<()> {
    commit(
        connection,
        vec![CompanyEvent::new(
            "message.requeued",
            recipient,
            json!({
                "message_id": message_id,
                "recipient_employee_id": recipient,
                "reason": "processing_requeued",
            }),
        )],
        Vec::new(),
        now,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn commit_retry_queued(
    connection: &Connection,
    message_id: i64,
    thread_id: i64,
    sender_employee_id: &str,
    recipient: &str,
    task_id: Option<&str>,
    priority: u8,
    now: i64,
) -> AppResult<()> {
    let event = CompanyEvent::new(
        "message.queued",
        recipient,
        json!({
            "message_id": message_id,
            "thread_id": thread_id,
            "sender_employee_id": sender_employee_id,
            "recipient_employee_id": recipient,
            "task_id": task_id,
            "priority": priority,
            "retry": true,
        }),
    );
    let effect = PendingEffect::new(
        effect_id(message_id, recipient),
        recipient,
        DELIVER_KIND,
        json!({ "message_id": message_id, "recipient_employee_id": recipient }),
    )
    .with_priority(priority);
    commit(connection, vec![event], vec![effect], now)
}

pub(super) fn delivery_job(
    connection: &Connection,
    message_id: i64,
    recipient: &str,
) -> AppResult<Option<(QueuedDelivery, String)>> {
    connection
        .query_row(
            "SELECT m.id, m.thread_id, m.sender_employee_id, d.recipient_employee_id,
                    m.body, d.priority, m.task_id, d.status
             FROM company_message_deliveries d
             JOIN company_messages m ON m.id = d.message_id
             WHERE m.id = ?1 AND d.recipient_employee_id = ?2",
            params![message_id, recipient],
            |row| {
                Ok((
                    QueuedDelivery {
                        message_id: row.get(0)?,
                        thread_id: row.get(1)?,
                        sender_employee_id: row.get(2)?,
                        recipient_employee_id: row.get(3)?,
                        body: row.get(4)?,
                        priority: row.get::<_, i64>(5)?.clamp(0, 255) as u8,
                        task_id: row.get(6)?,
                    },
                    row.get::<_, String>(7)?,
                ))
            },
        )
        .optional()
        .map_err(|error| sqlite("reading delivery job", error))
}

/// Look up the effective priority for one delivery (used when re-queueing).
pub(super) fn delivery_priority(
    connection: &Connection,
    message_id: i64,
    recipient: &str,
) -> AppResult<u8> {
    let priority: Option<i64> = connection
        .query_row(
            "SELECT priority FROM company_message_deliveries
             WHERE message_id = ?1 AND recipient_employee_id = ?2",
            params![message_id, recipient],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| sqlite("reading delivery priority", error))?;
    Ok(priority.map(|value| value.clamp(0, 255) as u8).unwrap_or(1))
}
