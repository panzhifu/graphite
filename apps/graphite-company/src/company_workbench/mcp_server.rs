//! Headless stdio MCP server exposing company tools to external agent backends.
//!
//! External agents (Claude Code / Codex / ACP) are launched with this same
//! executable in `company-mcp` mode. Every MCP `tools/call` runs through the
//! employee's `CompanyRuntime` dispatcher, so capability checks, risk policy,
//! sandbox-aware shell rules and audit stay on the Graphite side.

use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pg_agent_core::{
    PermissionDecision, PermissionMode, PermissionPolicy, ToolDispatcher, ToolRisk, ToolSpec,
};
use pg_shell::{ShellDecision, ShellPolicy};
use serde_json::{Value, json};

use super::company_dispatcher::CompanyDispatcher;
use super::company_tools::CompanyRuntime;
use super::mcp_approval::{McpApprovalEndpoint, request_approval};
use super::permissions::CompanyPermissions;

const DEFAULT_PERMISSION_MODE: &str = "trust";
const APPROVE_PERMISSION_TOOL: &str = "approve_permission";
const SUPPLIED_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct McpServerArgs {
    pub(crate) config_root: PathBuf,
    pub(crate) employee_id: String,
    pub(crate) session_id: String,
    pub(crate) task_id: Option<String>,
    pub(crate) permission_mode: String,
    pub(crate) approval: Option<McpApprovalEndpoint>,
    pub(crate) activity_addr: Option<String>,
    pub(crate) session_events: Option<PathBuf>,
}

impl McpServerArgs {
    pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut config_root = None;
        let mut employee_id = None;
        let mut session_id = None;
        let mut task_id = None;
        let mut permission_mode = DEFAULT_PERMISSION_MODE.to_owned();
        let mut approval_addr = None;
        let mut approval_token = None;
        let mut activity_addr = None;
        let mut session_events = None;
        let mut iter = args.into_iter();
        while let Some(flag) = iter.next() {
            let flag = flag.to_string_lossy().into_owned();
            let value = iter
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?
                .to_string_lossy()
                .into_owned();
            match flag.as_str() {
                "--config-root" => config_root = Some(PathBuf::from(value)),
                "--employee" => employee_id = Some(value),
                "--session" => session_id = Some(value),
                "--task-id" => task_id = Some(value),
                "--permission-mode" => permission_mode = value,
                "--approval-addr" => approval_addr = Some(value),
                "--approval-token" => approval_token = Some(value),
                "--activity-addr" => activity_addr = Some(value),
                "--session-events" => session_events = Some(PathBuf::from(value)),
                other => return Err(format!("unknown company-mcp argument: {other}")),
            }
        }
        let approval = match (approval_addr, approval_token) {
            (Some(addr), Some(token)) => Some(McpApprovalEndpoint { addr, token }),
            (None, None) => None,
            _ => {
                return Err(
                    "--approval-addr and --approval-token must be provided together".into(),
                );
            }
        };
        Ok(Self {
            config_root: config_root.ok_or("--config-root is required")?,
            employee_id: employee_id.ok_or("--employee is required")?,
            session_id: session_id.ok_or("--session is required")?,
            task_id,
            permission_mode,
            approval,
            activity_addr,
            session_events,
        })
    }
}

#[derive(Clone)]
pub(crate) struct McpTool {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) input_schema: Value,
}

pub(crate) trait McpHandler {
    fn tools(&self) -> Vec<McpTool>;
    fn call(&mut self, name: &str, arguments: &Value) -> Result<String, String>;
}

pub(crate) struct CompanyMcpBridge {
    dispatcher: CompanyDispatcher,
    employee_id: String,
    db_path: PathBuf,
    task_id: Option<String>,
    fallback_task_id: Option<String>,
    permission_mode: String,
    approval: Option<McpApprovalEndpoint>,
    activity_addr: Option<String>,
    session_events_path: Option<PathBuf>,
    session_events: Arc<Mutex<Vec<pg_agent_core::SessionEvent>>>,
    sandbox_first: bool,
    specs: Vec<ToolSpec>,
}

impl CompanyMcpBridge {
    pub(crate) fn open(args: &McpServerArgs) -> Result<Self, String> {
        let mut runtime = CompanyRuntime::open_at(&args.config_root, &args.employee_id)?;
        let sandbox_mode = super::code_tool::current_mode(&runtime.context, &args.session_id);
        let sandbox_first = sandbox_mode == pg_shell::SandboxMode::WorkspaceWrite
            && pg_shell::sandbox::backend() != pg_shell::SandboxBackend::PolicyOnly;
        let resolved = runtime.registry.resolve(runtime.profile, &runtime.access);
        let loaded: Vec<String> = resolved
            .specs()
            .iter()
            .filter(|spec| spec.exposure() == pg_tool_api::ToolExposure::Deferred)
            .map(|spec| spec.name.clone())
            .collect();
        let db_path = args.config_root.join("agent-company/agent_company.db");
        super::task_activity_store::ensure_schema(&db_path)?;
        let session_events = Arc::new(Mutex::new(Vec::new()));
        if args.session_events.is_some() {
            runtime.context.session_events = Some(session_events.clone());
        }
        let dispatcher = runtime.into_dispatcher_with_loaded(loaded);
        let mut specs: Vec<ToolSpec> = dispatcher
            .specs()
            .into_iter()
            .filter(|spec| spec.name != super::tool_search::TOOL_SEARCH_NAME)
            .collect();
        specs.sort_by(|left, right| left.name.cmp(&right.name));
        let fallback_task_id = resolve_fallback_task(&args.config_root, &args.employee_id);
        Ok(Self {
            dispatcher,
            employee_id: args.employee_id.clone(),
            db_path,
            task_id: args.task_id.clone(),
            fallback_task_id,
            permission_mode: args.permission_mode.clone(),
            approval: args.approval.clone(),
            activity_addr: args.activity_addr.clone(),
            session_events_path: args.session_events.clone(),
            session_events,
            sandbox_first,
            specs,
        })
    }

    fn audit(&self, name: &str, arguments: &Value) {
        let Ok(mut permissions) = CompanyPermissions::open(&self.db_path) else {
            return;
        };
        let rendered = arguments.to_string();
        let detail: String = rendered.chars().take(500).collect();
        let detail = format!("arguments={detail}");
        if let Err(error) = permissions.record_audit(
            &self.employee_id,
            name,
            "agent.backend.tool",
            None,
            Some(&detail),
        ) {
            log::warn!(target: "company.mcp_server", "failed to audit tool call: {error}");
        }
    }
}

impl McpHandler for CompanyMcpBridge {
    fn tools(&self) -> Vec<McpTool> {
        let mut tools: Vec<McpTool> = self
            .specs
            .iter()
            .map(|spec| McpTool {
                name: spec.name.clone(),
                description: spec.description.clone(),
                input_schema: spec.parameters.clone(),
            })
            .collect();
        if self.approval.is_some() {
            tools.push(McpTool {
                name: APPROVE_PERMISSION_TOOL.into(),
                description: "Approve or deny a Claude Code tool permission request through Graphite.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "tool_name": { "type": "string" },
                        "input": { "type": "object" },
                        "tool_use_id": { "type": "string" }
                    },
                    "required": ["tool_name", "input"]
                }),
            });
        }
        tools
    }

    fn call(&mut self, name: &str, arguments: &Value) -> Result<String, String> {
        if name == APPROVE_PERMISSION_TOOL {
            return self.approve_permission(arguments);
        }
        let Some(risk) = self.dispatcher.risk(name) else {
            return Err(format!("未知工具或当前员工无权使用：{name}"));
        };
        match permission_verdict(
            &self.permission_mode,
            risk,
            name,
            arguments,
            self.sandbox_first,
        ) {
            PermissionVerdict::Allow => {}
            PermissionVerdict::Deny(message) => return Err(message),
            PermissionVerdict::Ask => {
                let Some(endpoint) = &self.approval else {
                    return Err(format!(
                        "工具 `{name}` 需要交互审批，但当前外部回合未提供审批通道"
                    ));
                };
                if !request_approval(endpoint, name, arguments)? {
                    return Err(format!("工具 `{name}` 的审批未通过或被拒绝"));
                }
            }
        }
        self.audit(name, arguments);
        let activity_task = activity_task_id(self.task_id.as_deref(), arguments)
            .map(str::to_owned)
            .or_else(|| self.fallback_task_id.clone());
        if let Some(task_id) = activity_task.as_deref() {
            self.record_activity(
                task_id,
                super::task_activity::TaskActivityStatus::Running,
                format!("调用 {name}"),
            );
        }
        let outcome = self
            .dispatcher
            .execute(name, arguments)
            .map_err(|error| error.to_string());
        if let Some(task_id) = activity_task.as_deref() {
            match &outcome {
                Ok(_) => self.record_activity(
                    task_id,
                    super::task_activity::TaskActivityStatus::Completed,
                    format!("{name} 完成"),
                ),
                Err(error) => self.record_activity(
                    task_id,
                    super::task_activity::TaskActivityStatus::Error,
                    format!("{name} 失败 · {error}"),
                ),
            }
        }
        self.flush_session_events();
        outcome
    }
}

impl CompanyMcpBridge {
    fn record_activity(
        &self,
        task_id: &str,
        status: super::task_activity::TaskActivityStatus,
        preview: String,
    ) {
        let inserted = super::task_activity_store::insert(
            &self.db_path,
            task_id,
            status,
            "tool",
            &preview,
            super::task_activity_store::now_millis(),
        )
        .is_ok();
        if inserted && let Some(endpoint) = &self.activity_addr {
            let _ = super::task_activity_notify::send_ping(endpoint);
        }
    }
}

fn resolve_fallback_task(config_root: &Path, employee_id: &str) -> Option<String> {
    let department_id = employee_department_id(config_root, employee_id);
    let workspace = super::workspace_store::CompanyWorkspace::new(config_root.to_path_buf());
    let repository =
        super::canvas_task_repository::CanvasTaskRepository::open_in_workspace(&workspace).ok()?;
    let tasks = super::ledger::TaskLedger::new(repository).list().ok()?;
    if let Some(task_id) = fallback_task_id(&tasks, employee_id, department_id.as_deref()) {
        return Some(task_id);
    }
    create_fallback_task(config_root, employee_id, department_id.as_deref())
}

fn create_fallback_task(
    config_root: &Path,
    employee_id: &str,
    department_id: Option<&str>,
) -> Option<String> {
    let department = department_id
        .and_then(|raw| raw.parse::<i64>().ok())
        .and_then(|id| super::model::DepartmentId::new(id.to_string()).ok());
    let assignee = super::model::EmployeeId::new(employee_id).ok();
    let task = super::task::Task::new(
        format!("外部 Agent 会话 · {employee_id}"),
        department,
        assignee,
        Vec::new(),
    )
    .ok()?;
    let workspace = super::workspace_store::CompanyWorkspace::new(config_root.to_path_buf());
    let repository =
        super::canvas_task_repository::CanvasTaskRepository::open_in_workspace(&workspace).ok()?;
    super::ledger::TaskLedger::new(repository)
        .create(task)
        .ok()
        .map(|task| task.id().to_string())
}

fn employee_department_id(config_root: &Path, employee_id: &str) -> Option<String> {
    let company = pg_employee::directory::compat::DirectoryCompany::open_at(config_root).ok()?;
    let snapshot = company.directory().snapshot().ok()?;
    snapshot
        .employees
        .iter()
        .find(|node| node.employee_id.as_str() == employee_id)
        .and_then(|node| {
            node.profile
                .department
                .as_ref()
                .map(|department| department.id.to_string())
        })
}

fn fallback_task_id(
    tasks: &[super::task::Task],
    employee_id: &str,
    department_id: Option<&str>,
) -> Option<String> {
    let pick = |pool: &[&super::task::Task], filter: &dyn Fn(&super::task::Task) -> bool| {
        pool.iter()
            .copied()
            .filter(|task| filter(task))
            .max_by_key(|task| (fallback_status_rank(task.status()), task.updated_at()))
            .map(|task| task.id().to_string())
    };
    let assigned = |task: &super::task::Task| {
        task.assignee_id()
            .is_some_and(|assignee| assignee.as_str() == employee_id)
    };
    let in_department = |task: &super::task::Task| {
        department_id.is_some_and(|department_id| {
            task.department_id()
                .is_some_and(|department| department.as_str() == department_id)
        })
    };
    let active: Vec<&super::task::Task> = tasks
        .iter()
        .filter(|task| !task.status().is_terminal())
        .collect();
    pick(&active, &assigned)
        .or_else(|| pick(&active, &in_department))
        .or_else(|| pick(&active, &|_| true))
        .or_else(|| {
            let all: Vec<&super::task::Task> = tasks.iter().collect();
            pick(&all, &assigned)
        })
        .or_else(|| {
            let all: Vec<&super::task::Task> = tasks.iter().collect();
            pick(&all, &in_department)
        })
        .or_else(|| {
            let all: Vec<&super::task::Task> = tasks.iter().collect();
            pick(&all, &|_| true)
        })
}

fn fallback_status_rank(status: super::model::TaskStatus) -> u8 {
    match status {
        super::model::TaskStatus::InProgress => 4,
        super::model::TaskStatus::AwaitingDocumentReview => 3,
        super::model::TaskStatus::Blocked => 2,
        super::model::TaskStatus::Ready => 1,
        super::model::TaskStatus::Proposed
        | super::model::TaskStatus::Completed
        | super::model::TaskStatus::Cancelled => 0,
    }
}

fn activity_task_id<'a>(server_task: Option<&'a str>, arguments: &'a Value) -> Option<&'a str> {
    arguments
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| server_task.map(str::trim).filter(|value| !value.is_empty()))
}

impl CompanyMcpBridge {
    fn approve_permission(&self, arguments: &Value) -> Result<String, String> {
        let Some(endpoint) = &self.approval else {
            return Ok(claude_permission_response(false, arguments).to_string());
        };
        let tool_name = arguments
            .get("tool_name")
            .and_then(Value::as_str)
            .unwrap_or("tool");
        let input = arguments.get("input").cloned().unwrap_or_else(|| json!({}));
        let (mapped_tool, mapped_arguments) = map_claude_permission_tool(tool_name, &input);
        let allowed = request_approval(endpoint, &mapped_tool, &mapped_arguments).unwrap_or(false);
        Ok(claude_permission_response(allowed, arguments).to_string())
    }

    fn flush_session_events(&self) {
        let events: Vec<pg_agent_core::SessionEvent> = {
            let mut guard = self
                .session_events
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            std::mem::take(&mut *guard)
        };
        let Some(path) = &self.session_events_path else {
            return;
        };
        append_spooled_events(path, &events);
    }
}

fn map_claude_permission_tool(tool_name: &str, input: &Value) -> (String, Value) {
    match tool_name {
        "Bash" | "bash" => {
            let command = input
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mut arguments = json!({ "command": command });
            if let Some(cwd) = input.get("cwd").and_then(Value::as_str) {
                arguments["workspace"] = json!(cwd);
            }
            ("developer.shell".into(), arguments)
        }
        other => (format!("claude.{other}"), input.clone()),
    }
}

fn claude_permission_response(allowed: bool, arguments: &Value) -> Value {
    if allowed {
        let input = arguments.get("input").cloned().unwrap_or_else(|| json!({}));
        let mut response = json!({ "behavior": "allow", "updatedInput": input });
        if let Some(tool_use_id) = arguments.get("tool_use_id").and_then(Value::as_str) {
            response["toolUseID"] = json!(tool_use_id);
        }
        response
    } else {
        json!({
            "behavior": "deny",
            "message": "用户或 Graphite 审批策略拒绝了该操作"
        })
    }
}

fn append_spooled_events(path: &Path, events: &[pg_agent_core::SessionEvent]) {
    if events.is_empty() {
        return;
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        log::warn!(target: "company.mcp_server", "failed to create session event spool dir: {error}");
        return;
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        Ok(mut file) => {
            for event in events {
                match serde_json::to_string(event) {
                    Ok(line) => {
                        let _ = writeln!(file, "{line}");
                    }
                    Err(error) => {
                        log::warn!(target: "company.mcp_server", "failed to encode session event: {error}");
                    }
                }
            }
            let _ = file.flush();
        }
        Err(error) => {
            log::warn!(target: "company.mcp_server", "failed to open session event spool: {error}");
        }
    }
}

/// Append session events written by the MCP subprocess to the parent session
/// and remove the spool file.
pub(crate) fn append_session_events(path: &Path, session: &mut pg_agent_core::Session) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(_) => return,
    };
    let _ = std::fs::remove_file(path);
    for line in text.lines() {
        match serde_json::from_str::<pg_agent_core::SessionEvent>(line) {
            Ok(event) => {
                session.append(event);
            }
            Err(error) => {
                log::warn!(target: "company.mcp_server", "failed to decode spooled session event: {error}");
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PermissionVerdict {
    Allow,
    Ask,
    Deny(String),
}

fn permission_verdict(
    mode: &str,
    risk: ToolRisk,
    tool: &str,
    arguments: &Value,
    sandbox_first: bool,
) -> PermissionVerdict {
    let permission = match mode.trim().to_ascii_lowercase().as_str() {
        "yolo" => PermissionMode::Yolo,
        "readonly" => PermissionMode::Readonly,
        "deny" => PermissionMode::Deny,
        _ => PermissionMode::Trust,
    };
    match PermissionPolicy::new(permission).decide(risk) {
        PermissionDecision::Allow => return PermissionVerdict::Allow,
        PermissionDecision::Deny => {
            return PermissionVerdict::Deny(format!("权限模式 `{mode}` 拒绝工具 `{tool}`"));
        }
        PermissionDecision::Ask => {}
    }
    if tool == "developer.worktree" {
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(action, "create" | "list" | "review" | "prepare") {
            return PermissionVerdict::Allow;
        }
    }
    if matches!(tool, "developer.shell" | "developer.terminal.send")
        && let Some(command) = arguments.get("command").and_then(Value::as_str)
    {
        match ShellPolicy::default().evaluate(command) {
            ShellDecision::Allow => return PermissionVerdict::Allow,
            ShellDecision::Deny => {
                return PermissionVerdict::Deny(format!("Shell 命令被命令策略拒绝：{command}"));
            }
            ShellDecision::Ask if sandbox_first => return PermissionVerdict::Allow,
            ShellDecision::Ask => {}
        }
    }
    PermissionVerdict::Ask
}

fn handle_message(message: &Value, handler: &mut dyn McpHandler) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let outcome: Result<Value, (i64, String)> = match method {
        "initialize" => {
            let version = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or(SUPPLIED_PROTOCOL_VERSION);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "graphite-company",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }))
        }
        "notifications/initialized" | "notifications/cancelled" => return None,
        "ping" => Ok(json!({})),
        "tools/list" => {
            let tools: Vec<Value> = handler
                .tools()
                .into_iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": tool.input_schema
                    })
                })
                .collect();
            Ok(json!({ "tools": tools }))
        }
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match handler.call(name, &arguments) {
                Ok(output) => Ok(json!({
                    "content": [{ "type": "text", "text": output }],
                    "isError": false
                })),
                Err(error) => Ok(json!({
                    "content": [{ "type": "text", "text": error }],
                    "isError": true
                })),
            }
        }
        "resources/list" => Ok(json!({ "resources": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        other => Err((-32601, format!("method not found: {other}"))),
    };
    let id = id?;
    Some(match outcome {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    })
}

pub(crate) fn serve(
    reader: &mut dyn BufRead,
    writer: &mut dyn Write,
    handler: &mut dyn McpHandler,
) -> std::io::Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(response) = handle_message(&message, handler) {
            serde_json::to_writer(&mut *writer, &response)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

pub(crate) fn run_cli(args: impl IntoIterator<Item = OsString>) -> i32 {
    let args = match McpServerArgs::parse(args) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("company-mcp: {error}");
            return 2;
        }
    };
    let mut bridge = match CompanyMcpBridge::open(&args) {
        Ok(bridge) => bridge,
        Err(error) => {
            eprintln!("company-mcp: {error}");
            return 1;
        }
    };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    match serve(&mut reader, &mut writer, &mut bridge) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("company-mcp: {error}");
            1
        }
    }
}

#[cfg(test)]
#[path = "mcp_server_tests.rs"]
mod tests;
