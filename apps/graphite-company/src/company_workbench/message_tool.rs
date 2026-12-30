//! Company employee message bus tools: send direct messages (which trigger a
//! synchronous recipient agent turn), inspect message threads, and retry
//! failed deliveries.

use std::collections::HashMap;

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_employee::directory::compat::DirectoryCompany;
use pg_error::AppError;
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::canvas_task_repository::CanvasTaskRepository;
use super::ledger::TaskLedger;
use super::message_bus::{MessageBus, MessageRecord, authorize_direct_message, validate_body};
use super::model::TaskId;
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
                "Queue a persistent direct message to another active employee by employee id, display number, or exact name. Optional task_id attaches a structured task reference so the recipient can operate on that task directly without searching. The background worker delivers it in order when the recipient is idle and stores the recipient's final reply in the same thread. Cross-department messages require company.message.cross_department. Use company.message.query to read replies later."
            }
            Self::Retry => {
                "Requeue a failed delivery of a message you previously sent. Only the original sender may retry; the recipient must still be active and allowed by the message policy."
            }
            Self::Broadcast => {
                "Queue one department broadcast to every active employee in a department and its sub-departments (excluding the sender). Optional task_id attaches a structured task reference. Requires company.message.broadcast_department; department heads may broadcast to their own department subtree, while the boss may choose any department. Each recipient gets an independent queued delivery and reply in the same thread."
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
                    "body": {"type": "string", "description": "Message body (1-8000 characters)."},
                    "task_id": {"type": "string", "description": "Optional existing task id attached to this message; use it instead of describing or searching the task again."}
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
                    "body": {"type": "string", "description": "Broadcast body (1-8000 characters)."},
                    "task_id": {"type": "string", "description": "Optional existing task id attached to this broadcast."}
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

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum MessageArgs {
    Query(MessageQueryArgs),
    Send(MessageSendArgs),
    Retry(MessageRetryArgs),
    Broadcast(MessageBroadcastArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageQueryArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageSendArgs {
    pub to: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageRetryArgs {
    pub message_id: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageBroadcastArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

impl Tool<CompanyPermissionContext> for MessageTool {
    type Args = MessageArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        self.op.parameters()
    }

    fn risk(&self) -> ToolRisk {
        self.op.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(self.op.capability()).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<MessageArgs> {
        match self.op {
            MessageOp::Query => serde_json::from_value::<MessageQueryArgs>(arguments)
                .map(MessageArgs::Query)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MessageOp::Send => serde_json::from_value::<MessageSendArgs>(arguments)
                .map(MessageArgs::Send)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MessageOp::Retry => serde_json::from_value::<MessageRetryArgs>(arguments)
                .map(MessageArgs::Retry)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            MessageOp::Broadcast => serde_json::from_value::<MessageBroadcastArgs>(arguments)
                .map(MessageArgs::Broadcast)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: MessageArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match args {
            MessageArgs::Query(args) => query(ctx, &args)?,
            MessageArgs::Send(args) => send(ctx, &args)?,
            MessageArgs::Retry(args) => retry(ctx, &args)?,
            MessageArgs::Broadcast(args) => broadcast(ctx, &args)?,
        };
        Ok(ToolOutput::json(value))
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

fn query(ctx: &CompanyPermissionContext, args: &MessageQueryArgs) -> AgentResult<Value> {
    let scope = args
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
        .unwrap_or("inbox");
    let thread_id = args.thread_id.filter(|value| *value > 0);
    let status = args
        .status
        .as_deref()
        .map(str::trim)
        .filter(|status| !status.is_empty());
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
    let limit = args
        .limit
        .map(|value| value.clamp(1, 100) as usize)
        .unwrap_or(20);
    let bus = open_bus(ctx)?;
    let mut messages = bus
        .query(&ctx.actor, scope, thread_id, status, limit)
        .map_err(tool_error)?;
    attach_task_metadata(ctx, &mut messages);
    let company = open_company(ctx)?;
    let roster = roster(&company)?;
    let rows: Vec<Value> = messages
        .iter()
        .map(|message| message_json(message, &roster))
        .collect();
    Ok(json!({"count": rows.len(), "messages": rows}))
}

fn send(ctx: &mut CompanyPermissionContext, args: &MessageSendArgs) -> AgentResult<Value> {
    let to = args.to.trim();
    if to.is_empty() {
        return Err(invalid("to must be a non-empty string"));
    }
    let body = validate_body(args.body.trim()).map_err(tool_error)?;
    let task_id = resolve_task_reference(ctx, args.task_id.as_deref())?;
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
        .create_direct(&ctx.actor, &recipient_id, &body, task_id.as_deref())
        .map_err(tool_error)?;
    audit(
        ctx,
        &recipient_id,
        "message.send",
        &format!(
            "thread={} message={} task={}",
            created.thread_id,
            created.message_id,
            task_id.as_deref().unwrap_or("-")
        ),
    );
    let roster = roster(&company)?;
    Ok(queued_json(&created, &roster))
}

fn retry(ctx: &mut CompanyPermissionContext, args: &MessageRetryArgs) -> AgentResult<Value> {
    let message_id = args.message_id;
    if message_id <= 0 {
        return Err(invalid("message_id must be a positive integer"));
    }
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
        recipient_employee_id: retry.recipient_employee_id,
        task_id: retry.task_id,
    };
    Ok(queued_json(&created, &roster))
}

fn broadcast(
    ctx: &mut CompanyPermissionContext,
    args: &MessageBroadcastArgs,
) -> AgentResult<Value> {
    let body = validate_body(args.body.trim()).map_err(tool_error)?;
    let task_id = resolve_task_reference(ctx, args.task_id.as_deref())?;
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
    let target = match args
        .department
        .as_deref()
        .map(str::trim)
        .filter(|department| !department.is_empty())
    {
        Some(name) => snapshot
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
    let mut bus = open_bus(ctx)?;
    let (message_id, thread_id, ids) = bus
        .create_many(&ctx.actor, &recipients, &body, task_id.as_deref(), 2)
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
        "task_id": task_id,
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
        if steps > snapshot.departments.len() {
            break;
        }
        current = snapshot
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
        "task_id": created.task_id,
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
    let task = message.task_id.as_ref().map(|id| {
        json!({
            "task_id": id,
            "title": message.task_title,
            "status": message.task_status,
        })
    });
    json!({
        "message_id": message.message_id,
        "thread_id": message.thread_id,
        "reply_to_id": message.reply_to_id,
        "sender": employee_json(roster, &message.sender_employee_id),
        "body": message.body,
        "task_id": message.task_id,
        "task": task,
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

fn resolve_task_reference(
    ctx: &CompanyPermissionContext,
    task_id: Option<&str>,
) -> AgentResult<Option<String>> {
    let Some(raw) = task_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let id = TaskId::parse(raw).map_err(|_| invalid("invalid task_id"))?;
    let repository = CanvasTaskRepository::open_in_workspace(&ctx.workspace).map_err(tool_error)?;
    let task = TaskLedger::new(repository).get(id).map_err(tool_error)?;
    Ok(Some(task.id().to_string()))
}

fn attach_task_metadata(ctx: &CompanyPermissionContext, messages: &mut [MessageRecord]) {
    if !messages.iter().any(|message| message.task_id.is_some()) {
        return;
    }
    let Ok(repository) = CanvasTaskRepository::open_in_workspace(&ctx.workspace) else {
        return;
    };
    let Ok(tasks) = TaskLedger::new(repository).list() else {
        return;
    };
    let summaries: HashMap<String, (String, String)> = tasks
        .into_iter()
        .map(|task| {
            (
                task.id().to_string(),
                (task.title().to_owned(), task.status().to_string()),
            )
        })
        .collect();
    for message in messages {
        if let Some(id) = message.task_id.as_deref()
            && let Some((title, status)) = summaries.get(id)
        {
            message.task_title = Some(title.clone());
            message.task_status = Some(status.clone());
        }
    }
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
