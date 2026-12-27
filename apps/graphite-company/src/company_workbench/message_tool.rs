//! Company employee message bus tools: send direct messages (which trigger a
//! synchronous recipient agent turn), inspect message threads, and retry
//! failed deliveries.

use std::collections::HashMap;

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_employee::directory::compat::DirectoryCompany;
use pg_error::AppError;
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::message_bus::{
    MAX_BODY_CHARS, MessageBus, PeerTurnRequest, authorize_direct_message, validate_body,
};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageOp {
    Query,
    Send,
    Retry,
}

impl MessageOp {
    pub const ALL: [Self; 3] = [Self::Query, Self::Send, Self::Retry];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.message.query",
            Self::Send => "company.message.send",
            Self::Retry => "company.message.retry",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query => capabilities::MESSAGE_READ,
            Self::Send | Self::Retry => capabilities::MESSAGE_SEND,
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query => ToolRisk::ReadOnly,
            Self::Send | Self::Retry => ToolRisk::Write,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "Query persisted company employee messages: inbox, sent, or one thread. Returns sender/recipient profiles, bodies, delivery status, errors and timestamps."
            }
            Self::Send => {
                "Send a persistent direct message to another active employee by employee id, display number, or exact name. The recipient agent runs one turn using its own permissions and its final reply is returned to you. Cross-department messages require company.message.cross_department. A running recipient is not interrupted; the delivery is recorded as failed and can be retried."
            }
            Self::Retry => {
                "Retry a failed delivery of a message you previously sent. Only the original sender may retry; the recipient must still be active and allowed by the message policy."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Query => json!({
                "type": "object",
                "properties": {
                    "scope": {"type": "string", "enum": ["inbox", "sent", "thread"], "description": "Defaults to inbox."},
                    "thread_id": {"type": "integer", "minimum": 1, "description": "Required when scope=thread."},
                    "status": {"type": "string", "enum": ["queued", "processing", "replied", "failed", "delivered"]},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 100}
                },
                "additionalProperties": false
            }),
            Self::Send => json!({
                "type": "object",
                "properties": {
                    "to": {"type": "string", "description": "Recipient employee id (GH-xxxx), display number, or exact name."},
                    "body": {"type": "string", "description": "Message body (1-8000 characters)."}
                },
                "required": ["to", "body"],
                "additionalProperties": false
            }),
            Self::Retry => json!({
                "type": "object",
                "properties": {
                    "message_id": {"type": "integer", "minimum": 1}
                },
                "required": ["message_id"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct MessageTool {
    op: MessageOp,
}

impl MessageTool {
    pub fn all() -> Vec<Self> {
        MessageOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: MessageOp) -> Self {
        Self { op }
    }
}

impl Tool<CompanyPermissionContext> for MessageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.op.name().into(),
            description: self.op.description().into(),
            parameters: self.op.parameters(),
            risk: self.op.risk(),
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let value = match self.op {
            MessageOp::Query => query(ctx, object)?,
            MessageOp::Send => send(ctx, object)?,
            MessageOp::Retry => retry(ctx, object)?,
        };
        serde_json::to_string(&value)
            .map_err(|error| invalid(&format!("serialize result: {error}")))
    }
}

fn open_company(ctx: &CompanyPermissionContext) -> AgentResult<DirectoryCompany> {
    ctx.workspace.data_dir().map_err(tool_error)?;
    DirectoryCompany::open_at(&ctx.workspace.config_root).map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            format!("无法打开员工总览：{error}"),
        ))
    })
}

fn open_bus(ctx: &CompanyPermissionContext) -> AgentResult<MessageBus> {
    let path = ctx.workspace.database_path().map_err(tool_error)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::StorageIoError,
                format!("无法创建消息数据库目录：{error}"),
            ))
        })?;
    }
    MessageBus::open(&path).map_err(tool_error)
}

fn query(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["scope", "thread_id", "status", "limit"])?;
    let scope = optional_str(object, "scope")?.unwrap_or("inbox");
    let thread_id = object
        .get("thread_id")
        .and_then(Value::as_i64)
        .filter(|value| *value > 0);
    let status = optional_str(object, "status")?;
    if let Some(status) = status
        && !matches!(
            status,
            "queued" | "processing" | "replied" | "failed" | "delivered"
        )
    {
        return Err(invalid("unknown message status"));
    }
    if scope == "thread" && thread_id.is_none() {
        return Err(invalid("scope=thread requires thread_id"));
    }
    let limit = object
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 100) as usize)
        .unwrap_or(20);
    let bus = open_bus(ctx)?;
    let messages = bus
        .query(&ctx.actor, scope, thread_id, status, limit)
        .map_err(tool_error)?;
    let company = open_company(ctx)?;
    let roster = roster(&company)?;
    let rows: Vec<Value> = messages
        .iter()
        .map(|message| message_json(message, &roster))
        .collect();
    Ok(json!({"count": rows.len(), "messages": rows}))
}

fn send(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["to", "body"])?;
    require_keys(object, &["to", "body"])?;
    let to = required_str(object, "to")?;
    let body = validate_body(required_str(object, "body")?).map_err(tool_error)?;
    let company = open_company(ctx)?;
    let recipient = company
        .profile(to, true)
        .map_err(|error| tool_error(AppError::new(pg_error::ErrorCode::InvalidArgument, error)))?;
    let recipient_id = recipient.employee_id.clone();
    if recipient_id == ctx.actor {
        return Err(invalid("不能给自己发送消息"));
    }
    authorize_direct_message(&ctx.permissions, &ctx.org, &ctx.actor, &recipient_id)
        .map_err(tool_error)?;
    let mut bus = open_bus(ctx)?;
    let created = bus
        .create_direct(&ctx.actor, &recipient_id, &body)
        .map_err(tool_error)?;
    audit(
        ctx,
        &recipient_id,
        "message.send",
        &format!(
            "thread={} message={}",
            created.thread_id, created.message_id
        ),
    );
    let roster = roster(&company)?;
    deliver_created(ctx, &mut bus, created, &body, &roster)
}

fn retry(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["message_id"])?;
    require_keys(object, &["message_id"])?;
    let message_id = object
        .get("message_id")
        .and_then(Value::as_i64)
        .filter(|value| *value > 0)
        .ok_or_else(|| invalid("message_id must be a positive integer"))?;
    let company = open_company(ctx)?;
    let mut bus = open_bus(ctx)?;
    let retry = bus
        .retry_candidate(message_id, &ctx.actor)
        .map_err(tool_error)?;
    company
        .profile(&retry.recipient_employee_id, false)
        .map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::InvalidArgument,
                format!("接收方已不在任：{error}"),
            ))
        })?;
    authorize_direct_message(
        &ctx.permissions,
        &ctx.org,
        &ctx.actor,
        &retry.recipient_employee_id,
    )
    .map_err(tool_error)?;
    bus.reset_for_retry(retry.message_id, &retry.recipient_employee_id)
        .map_err(tool_error)?;
    audit(
        ctx,
        &retry.recipient_employee_id,
        "message.retry",
        &format!("thread={} message={}", retry.thread_id, retry.message_id),
    );
    let roster = roster(&company)?;
    let created = super::message_bus::SentMessage {
        message_id: retry.message_id,
        thread_id: retry.thread_id,
        recipient_employee_id: retry.recipient_employee_id.clone(),
    };
    deliver_created(ctx, &mut bus, created, &retry.body, &roster)
}

fn deliver_created(
    ctx: &mut CompanyPermissionContext,
    bus: &mut MessageBus,
    created: super::message_bus::SentMessage,
    body: &str,
    roster: &HashMap<String, EmployeeInfo>,
) -> AgentResult<Value> {
    let sender_name = roster
        .get(&ctx.actor)
        .map(|info| info.name.clone())
        .unwrap_or_else(|| ctx.actor.clone());
    let recipient_name = roster
        .get(&created.recipient_employee_id)
        .map(|info| info.name.clone())
        .unwrap_or_else(|| created.recipient_employee_id.clone());
    let request = PeerTurnRequest {
        message_id: created.message_id,
        thread_id: created.thread_id,
        sender_employee_id: ctx.actor.clone(),
        sender_name,
        recipient_employee_id: created.recipient_employee_id.clone(),
        recipient_name,
        body: body.to_owned(),
    };
    bus.mark_processing(created.message_id, &created.recipient_employee_id)
        .map_err(tool_error)?;
    let Some(delivery) = ctx.peer_delivery.clone() else {
        let error = "消息投递服务不可用（当前环境没有员工 Agent 运行器）";
        bus.mark_failed(created.message_id, &created.recipient_employee_id, error)
            .map_err(tool_error)?;
        return Ok(failed_json(&created, roster, error));
    };
    match delivery.deliver(request) {
        Ok(reply) => {
            let reply: String = reply.trim().chars().take(MAX_BODY_CHARS).collect();
            if reply.is_empty() {
                let error = "接收方返回了空回复";
                bus.mark_failed(created.message_id, &created.recipient_employee_id, error)
                    .map_err(tool_error)?;
                return Ok(failed_json(&created, roster, error));
            }
            let reply_id = bus
                .complete_reply(created.message_id, &created.recipient_employee_id, &reply)
                .map_err(tool_error)?;
            if let Err(error) = ctx.permissions.record_audit(
                &created.recipient_employee_id,
                &ctx.actor,
                "message.reply",
                Some(capabilities::MESSAGE_SEND),
                Some(&format!("thread={} reply={}", created.thread_id, reply_id)),
            ) {
                log::warn!(target: "company.message", "message reply audit failed: {error}");
            }
            Ok(json!({
                "thread_id": created.thread_id,
                "message_id": created.message_id,
                "recipient": employee_json(roster, &created.recipient_employee_id),
                "status": "replied",
                "reply": {
                    "message_id": reply_id,
                    "sender": employee_json(roster, &created.recipient_employee_id),
                    "body": reply,
                }
            }))
        }
        Err(error) => {
            bus.mark_failed(created.message_id, &created.recipient_employee_id, &error)
                .map_err(tool_error)?;
            Ok(failed_json(&created, roster, &error))
        }
    }
}

fn failed_json(
    created: &super::message_bus::SentMessage,
    roster: &HashMap<String, EmployeeInfo>,
    error: &str,
) -> Value {
    json!({
        "thread_id": created.thread_id,
        "message_id": created.message_id,
        "recipient": employee_json(roster, &created.recipient_employee_id),
        "status": "failed",
        "error": error,
    })
}

#[derive(Clone)]
struct EmployeeInfo {
    employee_id: String,
    display_number: String,
    name: String,
    active: bool,
}

fn roster(company: &DirectoryCompany) -> AgentResult<HashMap<String, EmployeeInfo>> {
    let snapshot = company.directory().snapshot().map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            error.to_string(),
        ))
    })?;
    let mut map = HashMap::new();
    for node in snapshot.employees {
        let employee_id = node.employee_id.to_string();
        let display_number = if node.profile.display_number.is_empty() {
            employee_id.clone()
        } else {
            node.profile.display_number.clone()
        };
        map.insert(
            employee_id.clone(),
            EmployeeInfo {
                employee_id,
                display_number,
                name: node.profile.name,
                active: pg_employee::directory::is_canvas_visible(node.profile.status),
            },
        );
    }
    Ok(map)
}

fn employee_json(roster: &HashMap<String, EmployeeInfo>, employee_id: &str) -> Value {
    match roster.get(employee_id) {
        Some(info) => json!({
            "employee_id": info.employee_id,
            "display_number": info.display_number,
            "name": info.name,
            "active": info.active,
        }),
        None => json!({
            "employee_id": employee_id,
            "display_number": employee_id,
            "name": employee_id,
            "active": false,
        }),
    }
}

fn message_json(
    message: &super::message_bus::MessageRecord,
    roster: &HashMap<String, EmployeeInfo>,
) -> Value {
    json!({
        "message_id": message.message_id,
        "thread_id": message.thread_id,
        "reply_to_id": message.reply_to_id,
        "sender": employee_json(roster, &message.sender_employee_id),
        "body": message.body,
        "created_at": message.created_at,
        "deliveries": message.deliveries.iter().map(|delivery| json!({
            "recipient": employee_json(roster, &delivery.recipient_employee_id),
            "status": delivery.status,
            "error": delivery.error,
            "created_at": delivery.created_at,
            "delivered_at": delivery.delivered_at,
            "completed_at": delivery.completed_at,
        })).collect::<Vec<_>>()
    })
}

fn audit(ctx: &mut CompanyPermissionContext, target: &str, action: &str, detail: &str) {
    if let Err(error) = ctx.permissions.record_audit(
        &ctx.actor,
        target,
        action,
        Some(capabilities::MESSAGE_SEND),
        Some(detail),
    ) {
        log::warn!(target: "company.message", "message audit failed: {error}");
    }
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(&format!("unknown argument {key}")));
    }
    Ok(())
}

fn require_keys(object: &Map<String, Value>, required: &[&str]) -> AgentResult<()> {
    for key in required {
        let present = object.get(*key).is_some_and(|value| {
            !value.is_null() && value.as_str().is_none_or(|s| !s.trim().is_empty())
        });
        if !present {
            return Err(invalid(&format!("missing required argument {key}")));
        }
    }
    Ok(())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn optional_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<Option<&'a str>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.trim())),
        Some(_) => Err(invalid(&format!("{key} must be a non-empty string"))),
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("company.message: {message}"))
}

fn tool_error(error: AppError) -> AgentError {
    AgentError::ToolFailed {
        name: "company.message".into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
#[path = "message_tool_tests.rs"]
mod tests;
