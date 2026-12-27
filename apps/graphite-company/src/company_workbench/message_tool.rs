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

use super::message_bus::{MAX_AUTO_DEPTH, MessageBus, authorize_direct_message, validate_body};
use super::permission_tool::CompanyPermissionContext;
use super::permissions::{DEFAULT_LEVEL, LEVEL_BOSS, capabilities};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageOp {
    Query,
    Send,
    Retry,
    Broadcast,
}

impl MessageOp {
    pub const ALL: [Self; 4] = [Self::Query, Self::Send, Self::Retry, Self::Broadcast];

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "company.message.query",
            Self::Send => "company.message.send",
            Self::Retry => "company.message.retry",
            Self::Broadcast => "company.message.broadcast",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Query => capabilities::MESSAGE_READ,
            Self::Send | Self::Retry => capabilities::MESSAGE_SEND,
            Self::Broadcast => capabilities::MESSAGE_BROADCAST_DEPARTMENT,
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Query => ToolRisk::ReadOnly,
            Self::Send | Self::Retry | Self::Broadcast => ToolRisk::Write,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Query => {
                "Query persisted company employee messages: inbox, sent, or one thread. Returns sender/recipient profiles, bodies, delivery status, errors and timestamps."
            }
            Self::Send => {
                "Queue a persistent direct message to another active employee by employee id, display number, or exact name. The background worker delivers it in order when the recipient is idle and stores the recipient's final reply in the same thread. Cross-department messages require company.message.cross_department. Use company.message.query to read replies later."
            }
            Self::Retry => {
                "Requeue a failed delivery of a message you previously sent. Only the original sender may retry; the recipient must still be active and allowed by the message policy."
            }
            Self::Broadcast => {
                "Queue one department broadcast to every active employee in a department and its sub-departments (excluding the sender). Requires company.message.broadcast_department; department heads may broadcast to their own department subtree, while the boss may choose any department. Each recipient gets an independent queued delivery and reply in the same thread."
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
            Self::Broadcast => json!({
                "type": "object",
                "properties": {
                    "department": {"type": "string", "description": "Department name; optional for department heads (defaults to own department), required for the boss."},
                    "body": {"type": "string", "description": "Broadcast body (1-8000 characters)."}
                },
                "required": ["body"],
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
            MessageOp::Broadcast => broadcast(ctx, object)?,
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
    if ctx.message_depth >= MAX_AUTO_DEPTH {
        return Err(invalid("消息自动嵌套深度超过上限（最多 2 层）"));
    }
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
        .create_direct(&ctx.actor, &recipient_id, &body, ctx.message_depth)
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
    Ok(queued_json(&created, &roster))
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
    if retry.depth >= MAX_AUTO_DEPTH {
        return Err(invalid("消息自动嵌套深度超过上限，不能重试"));
    }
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
        recipient_employee_id: retry.recipient_employee_id,
    };
    Ok(queued_json(&created, &roster))
}

fn broadcast(
    ctx: &mut CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(object, &["department", "body"])?;
    require_keys(object, &["body"])?;
    if ctx.message_depth >= MAX_AUTO_DEPTH {
        return Err(invalid("消息自动嵌套深度超过上限（最多 2 层）"));
    }
    let body = validate_body(required_str(object, "body")?).map_err(tool_error)?;
    let company = open_company(ctx)?;
    let snapshot = company.directory().snapshot().map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            error.to_string(),
        ))
    })?;
    let actor_node = snapshot
        .employees
        .iter()
        .find(|node| node.employee_id.as_str() == ctx.actor)
        .ok_or_else(|| invalid("发送方不是在职员工"))?;
    let actor_department = actor_node
        .profile
        .department
        .as_ref()
        .map(|dept| (dept.id, dept.name.clone()));
    let target = match optional_str(object, "department")? {
        Some(name) => snapshot
            .meta
            .departments
            .iter()
            .find(|dept| dept.name == name)
            .map(|dept| (dept.id, dept.name.clone()))
            .ok_or_else(|| invalid("部门不存在"))?,
        None => actor_department
            .clone()
            .ok_or_else(|| invalid("发送方没有所属部门，请指定 department"))?,
    };
    let level = ctx
        .permissions
        .employee_level(&ctx.actor)
        .map_err(tool_error)?
        .unwrap_or(DEFAULT_LEVEL);
    if level < LEVEL_BOSS {
        let Some((actor_dept, _)) = actor_department else {
            return Err(tool_error(AppError::new(
                pg_error::ErrorCode::PermissionDenied,
                "只有总智能体或部门总管可以发起部门广播",
            )));
        };
        if !department_in_subtree(&snapshot, target.0, actor_dept) {
            return Err(tool_error(AppError::new(
                pg_error::ErrorCode::PermissionDenied,
                "部门总管只能向本部门及下级部门广播",
            )));
        }
    }
    let recipients: Vec<String> = snapshot
        .visible_employees()
        .filter(|node| {
            node.employee_id.as_str() != ctx.actor
                && node
                    .profile
                    .department
                    .as_ref()
                    .is_some_and(|dept| department_in_subtree(&snapshot, dept.id, target.0))
        })
        .map(|node| node.employee_id.to_string())
        .collect();
    if recipients.is_empty() {
        return Err(invalid("该部门及下级部门没有其他在职员工"));
    }
    let recipients_with_depth: Vec<(String, u8)> = recipients
        .iter()
        .cloned()
        .map(|id| (id, ctx.message_depth))
        .collect();
    let mut bus = open_bus(ctx)?;
    let (message_id, thread_id, ids) = bus
        .create_many(&ctx.actor, &recipients_with_depth, &body)
        .map_err(tool_error)?;
    let target_label = format!("department:{}", target.0);
    if let Err(error) = ctx.permissions.record_audit(
        &ctx.actor,
        &target_label,
        "message.broadcast",
        Some(capabilities::MESSAGE_BROADCAST_DEPARTMENT),
        Some(&format!(
            "thread={} message={} department={} recipients={}",
            thread_id,
            message_id,
            target.1,
            ids.len()
        )),
    ) {
        log::warn!(target: "company.message", "broadcast audit failed: {error}");
    }
    let roster = roster(&company)?;
    Ok(json!({
        "thread_id": thread_id,
        "message_id": message_id,
        "status": "queued",
        "department": {"id": target.0, "name": target.1},
        "recipient_count": ids.len(),
        "recipients": ids.iter().map(|id| employee_json(&roster, id)).collect::<Vec<_>>(),
        "message": "部门广播已进入后台投递队列；每位收件人的回复写入同一线程后可用 company.message.query 查看。"
    }))
}

fn department_in_subtree(
    snapshot: &pg_employee::directory::DirectorySnapshot,
    department_id: i64,
    ancestor_id: i64,
) -> bool {
    let mut current = Some(department_id);
    let mut steps = 0;
    while let Some(id) = current {
        if id == ancestor_id {
            return true;
        }
        steps += 1;
        if steps > snapshot.meta.departments.len() {
            break;
        }
        current = snapshot
            .meta
            .departments
            .iter()
            .find(|dept| dept.id == id)
            .and_then(|dept| dept.parent_id);
    }
    false
}

fn queued_json(
    created: &super::message_bus::SentMessage,
    roster: &HashMap<String, EmployeeInfo>,
) -> Value {
    json!({
        "thread_id": created.thread_id,
        "message_id": created.message_id,
        "recipient": employee_json(roster, &created.recipient_employee_id),
        "status": "queued",
        "message": "消息已进入后台投递队列；回复写入同一线程后可用 company.message.query 查看。"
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
