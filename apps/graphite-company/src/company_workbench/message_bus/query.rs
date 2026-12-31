//! Read queries for the persistent message store.

use pg_error::AppResult;
use rusqlite::params;

use crate::company_workbench::sqlite::error::sqlite;

use super::{DeliveryRecord, MessageBus, MessageRecord, invalid};

impl MessageBus {
    pub fn query(
        &self,
        actor: &str,
        scope: &str,
        thread_id: Option<i64>,
        status: Option<&str>,
        limit: usize,
    ) -> AppResult<Vec<MessageRecord>> {
        let limit = i64::try_from(limit.clamp(1, 100)).unwrap_or(100);
        let mut sql = String::from(
            "SELECT m.id, m.thread_id, m.reply_to_id, m.sender_employee_id, m.body, m.created_at,
                    (SELECT p.sender_employee_id FROM company_messages p WHERE p.id = m.reply_to_id),
                    m.task_id
             FROM company_messages m WHERE ",
        );
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        match scope {
            "inbox" => {
                sql.push_str(
                    "EXISTS (SELECT 1 FROM company_message_deliveries d
                     WHERE d.message_id = m.id AND d.recipient_employee_id = ?",
                );
                values.push(actor.to_owned().into());
                if let Some(status) = status {
                    sql.push_str(" AND d.status = ?");
                    values.push(status.to_owned().into());
                }
                sql.push(')');
            }
            "sent" => {
                sql.push_str("m.sender_employee_id = ?");
                values.push(actor.to_owned().into());
                if let Some(status) = status {
                    sql.push_str(
                        " AND EXISTS (SELECT 1 FROM company_message_deliveries d
                         WHERE d.message_id = m.id AND d.status = ?)",
                    );
                    values.push(status.to_owned().into());
                }
            }
            "thread" => {
                let Some(thread_id) = thread_id else {
                    return Err(invalid("scope=thread 需要 thread_id"));
                };
                sql.push_str(
                    "m.thread_id = ?
                     AND EXISTS (SELECT 1 FROM company_messages x
                         JOIN company_message_deliveries xd ON x.id = xd.message_id
                         WHERE x.thread_id = m.thread_id
                           AND (x.sender_employee_id = ? OR xd.recipient_employee_id = ?))",
                );
                values.push(thread_id.into());
                values.push(actor.to_owned().into());
                values.push(actor.to_owned().into());
                if let Some(status) = status {
                    sql.push_str(
                        " AND EXISTS (SELECT 1 FROM company_message_deliveries d
                         WHERE d.message_id = m.id AND d.status = ?)",
                    );
                    values.push(status.to_owned().into());
                }
            }
            other => return Err(invalid(format!("未知的消息查询范围：{other}"))),
        }
        if scope == "thread" {
            sql.push_str(" ORDER BY m.id ASC LIMIT ?");
        } else {
            sql.push_str(" ORDER BY m.id DESC LIMIT ?");
        }
        values.push(limit.into());
        let mut statement = self
            .connection
            .prepare(&sql)
            .map_err(|error| sqlite("preparing message query", error))?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                Ok(MessageRecord {
                    message_id: row.get(0)?,
                    thread_id: row.get(1)?,
                    reply_to_id: row.get(2)?,
                    reply_to_sender_id: row.get(6)?,
                    sender_employee_id: row.get(3)?,
                    body: row.get(4)?,
                    created_at: row.get(5)?,
                    task_id: row.get(7)?,
                    task_title: None,
                    task_status: None,
                    deliveries: Vec::new(),
                })
            })
            .map_err(|error| sqlite("querying messages", error))?;
        let mut messages = Vec::new();
        for row in rows {
            let mut message = row.map_err(|error| sqlite("reading message row", error))?;
            message.deliveries = self.deliveries(message.message_id)?;
            messages.push(message);
        }
        Ok(messages)
    }

    /// Recent messages involving one employee (sent or received), for UI.
    pub fn involving(&self, employee_id: &str, limit: usize) -> AppResult<Vec<MessageRecord>> {
        let limit = i64::try_from(limit.clamp(1, 200)).unwrap_or(200);
        let mut statement = self
            .connection
            .prepare(
                "SELECT m.id, m.thread_id, m.reply_to_id, m.sender_employee_id, m.body, m.created_at,
                        (SELECT p.sender_employee_id FROM company_messages p WHERE p.id = m.reply_to_id),
                        m.task_id
                 FROM company_messages m
                 WHERE m.sender_employee_id = ?1
                    OR EXISTS (SELECT 1 FROM company_message_deliveries d
                               WHERE d.message_id = m.id AND d.recipient_employee_id = ?1)
                 ORDER BY m.id DESC LIMIT ?2",
            )
            .map_err(|error| sqlite("preparing employee messages", error))?;
        let rows = statement
            .query_map(params![employee_id, limit], |row| {
                Ok(MessageRecord {
                    message_id: row.get(0)?,
                    thread_id: row.get(1)?,
                    reply_to_id: row.get(2)?,
                    reply_to_sender_id: row.get(6)?,
                    sender_employee_id: row.get(3)?,
                    body: row.get(4)?,
                    created_at: row.get(5)?,
                    task_id: row.get(7)?,
                    task_title: None,
                    task_status: None,
                    deliveries: Vec::new(),
                })
            })
            .map_err(|error| sqlite("querying employee messages", error))?;
        let mut messages = Vec::new();
        for row in rows {
            let mut message = row.map_err(|error| sqlite("reading employee message", error))?;
            message.deliveries = self.deliveries(message.message_id)?;
            messages.push(message);
        }
        Ok(messages)
    }

    fn deliveries(&self, message_id: i64) -> AppResult<Vec<DeliveryRecord>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT recipient_employee_id, status, error, created_at, delivered_at, completed_at
                 FROM company_message_deliveries
                 WHERE message_id = ?1 ORDER BY recipient_employee_id",
            )
            .map_err(|error| sqlite("preparing message deliveries", error))?;
        let rows = statement
            .query_map(params![message_id], |row| {
                Ok(DeliveryRecord {
                    recipient_employee_id: row.get(0)?,
                    status: row.get(1)?,
                    error: row.get(2)?,
                    created_at: row.get(3)?,
                    delivered_at: row.get(4)?,
                    completed_at: row.get(5)?,
                })
            })
            .map_err(|error| sqlite("querying message deliveries", error))?;
        let mut deliveries = Vec::new();
        for row in rows {
            deliveries.push(row.map_err(|error| sqlite("reading message delivery", error))?);
        }
        Ok(deliveries)
    }
}
