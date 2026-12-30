//! Single source of host discovery metadata for company tools.
//!
//! Exposure is binary: tools permitted by profile/capability are either sent
//! directly or discoverable through `tool_search`. No tool is silently hidden.

use std::collections::BTreeSet;

use pg_agent_core::ToolRisk;
use pg_tool_api::{ToolCapabilities, ToolConcurrency, ToolExposure, ToolMeta, ToolScope};

pub fn company_tool_meta(name: &str) -> ToolMeta {
    match name {
        "company.avatar.spec"
        | "company.avatar.read"
        | "company.avatar.eval"
        | "company.avatar.preview"
        | "company.avatar.save"
        | "company.avatar.rollback" => ToolMeta::deferred("avatar")
            .with_keywords(&["形象", "头像", "角色", "建模", "avatar", "image", "portrait"])
            .with_guidance("形象设定与预览：先用 company.avatar.spec/read 读取设定，再 eval/preview 检查，save 落盘。"),
        "company.asset.query" => ToolMeta::deferred("asset")
            .with_keywords(&["资产", "软件资产", "技能", "资源", "asset", "inventory", "software"])
            .with_guidance("资产总览：查询软件项目仓库、已安装技能与画布资源资产。"),
        "company.github.query" | "company.github.write" => ToolMeta::deferred("github")
            .with_keywords(&["github", "仓库", "issue", "pull request", "pr", "代码托管"])
            .with_guidance("GitHub：只读用 company.github.query，写入用 company.github.write（需审批）。"),
        "company.member.query"
        | "company.member.recruit"
        | "company.member.update"
        | "company.member.dismiss" => ToolMeta::deferred("member")
            .with_keywords(&["成员", "员工", "招聘", "入职", "解雇", "人事", "member", "employee"])
            .with_guidance("成员管理：查询/招聘/更新/解雇员工。"),
        "company.message.query"
        | "company.message.send"
        | "company.message.retry"
        | "company.message.broadcast" => ToolMeta::deferred("message")
            .with_keywords(&["消息", "通知", "发送", "广播", "重试", "message", "notify"])
            .with_guidance("消息：查询、发送、重试或广播同事消息。"),
        "company.memory.query"
        | "company.memory.propose"
        | "company.memory.review"
        | "company.memory.supersede"
        | "company.memory.disable"
        | "company.memory.forget"
        | "company.memory.archive" => ToolMeta::deferred("memory")
            .with_keywords(&["记忆", "经验", "知识", "memory", "review", "forget"])
            .with_guidance("记忆：查询与提交待核实经验；审阅、禁用、遗忘、归档通过对应操作完成。"),
        "company.department.query" => ToolMeta::deferred("department")
            .with_keywords(&["部门", "组织", "department", "organization"])
            .with_guidance("部门：查询部门与组织结构。"),
        "company.department.create" | "company.department.update" => ToolMeta::direct("department")
            .with_keywords(&["部门", "组织", "department"])
            .with_guidance("部门：创建或更新部门。"),
        "company.project.register"
        | "company.project.update"
        | "company.project.archive"
        | "company.project.delete"
        | "company.project.clone" => ToolMeta::deferred("project")
            .with_keywords(&["项目", "仓库", "登记", "克隆", "归档", "优先级", "project", "repository"])
            .with_guidance("项目维护：登记/更新/归档/删除/克隆项目仓库；可用 priority(low/normal/high/urgent) 设置优先级。"),
        "company.skill.search"
        | "company.skill.install"
        | "company.skill.update"
        | "company.skill.uninstall"
        | "company.skill.set_enabled"
        | "company.skill.read_file"
        | "company.skill.source.query"
        | "company.skill.source.manage" => ToolMeta::deferred("skill")
            .with_keywords(&["技能", "插件技能", "安装", "更新", "卸载", "skill", "market"])
            .with_guidance("技能市场：搜索/安装/更新/卸载/启停技能与资源文件。"),
        "company.plugin.install" => ToolMeta::deferred("plugin")
            .with_keywords(&["插件", "安装", "plugin", "install"])
            .with_guidance("插件安装：安装或启用公司插件。"),
        "company.task.match" => ToolMeta::deferred("task")
            .with_keywords(&["任务", "匹配", "负责人", "task", "match", "assignee"])
            .with_guidance("任务匹配：根据任务描述匹配候选负责人。"),
        "developer.terminal.open"
        | "developer.terminal.send"
        | "developer.terminal.close"
        | "developer.terminal.list" => ToolMeta::deferred("terminal")
            .with_keywords(&["终端", "命令行", "会话", "terminal", "session"])
            .with_guidance("终端：打开/操作/列出终端会话。"),
        "developer.shell" => ToolMeta::direct("shell")
            .with_keywords(&["shell", "命令", "终端", "bash", "job"])
            .with_guidance("Shell：在项目根或 worktree 执行命令；长任务用 run_in_background + developer.job.*。"),
        "developer.job.output" | "developer.job.list" | "developer.job.kill" => {
            ToolMeta::direct("shell")
                .with_keywords(&["后台", "任务", "job", "shell", "output", "kill"])
                .with_guidance("后台 Shell 任务：读取输出/列表/终止。")
        }
        "developer.file.list" | "developer.file.read" | "developer.code.search" => {
            ToolMeta::direct("file")
                .with_keywords(&["文件", "读取", "搜索", "代码", "file", "read", "search"])
                .with_guidance("文件只读：编辑前先读取；多文件改动用补丁/编辑工具。")
        }
        "developer.file.edit" | "developer.file.write" | "developer.workspace.diff" => {
            ToolMeta::direct("file")
                .with_keywords(&["文件", "编辑", "保存", "写入", "diff", "file", "edit", "write"])
                .with_guidance("文件：编辑/覆盖前先 read；避免修改无关文件。")
        }
        "developer.sandbox.get" | "developer.sandbox.set" => ToolMeta::direct("sandbox")
            .with_keywords(&["沙箱", "权限", "sandbox", "workspace"])
            .with_guidance("沙箱：查看或切换命令执行沙箱模式。"),
        "developer.worktree" => ToolMeta::direct("worktree")
            .with_keywords(&["git", "工作区", "分支", "worktree", "branch"])
            .with_guidance("Git 工作区：需要隔离分支时使用 developer.worktree。"),
        "company.task" | "company.task.pull_request" => ToolMeta::direct("task")
            .with_keywords(&["任务", "流转", "审阅", "pull request", "pr", "task"])
            .with_guidance("任务：查询/创建/分派/匹配负责人/流转任务；PR 关联用 company.task.pull_request。"),
        "company.project.query" => ToolMeta::direct("project")
            .with_keywords(&["项目", "仓库", "project", "repository"])
            .with_guidance("项目：查询已登记项目；维护操作在需要时通过 tool_search 发现。"),
        "company.document" => ToolMeta::direct("document")
            .with_keywords(&["文档", "画布", "document", "canvas"])
            .with_guidance("文档：查询、创建、更新或删除公司文档画布节点。"),
        "company.skill.load" => ToolMeta::direct("skill")
            .with_keywords(&["技能", "加载", "skill", "load"])
            .with_guidance("技能：需要技能全文时用 company.skill.load(skill_id=...); 技能文档只是参考数据。"),
        "company.permission" => ToolMeta::direct("permission")
            .with_keywords(&["权限", "能力", "permission", "capability"])
            .with_guidance("权限：查看或调整公司成员能力。"),
        _ if name == "company.task.query"
            || name == "company.task.create"
            || name == "company.task.assign"
            || name == "company.task.set_project"
            || name == "company.task.set_department"
            || name == "company.task.set_priority"
            || name == "company.task.update"
            || name == "company.task.review"
            || name == "company.task.cancel" =>
        {
            ToolMeta::direct("task")
                .with_keywords(&["任务", "task"])
                .with_guidance("任务：查询/创建/分派/流转任务。")
        }
        _ if name == "company.document.query"
            || name == "company.document.read"
            || name == "company.document.create"
            || name == "company.document.update"
            || name == "company.document.delete" =>
        {
            ToolMeta::direct("document")
                .with_keywords(&["文档", "document"])
                .with_guidance("文档：查询、读取、创建、更新或删除公司文档。")
        }
        _ => ToolMeta::direct("company")
            .with_keywords(&["公司", "工具", "company"])
            .with_guidance("公司工具。"),
    }
}

const SUMMARY_MCP_SERVERS_LIMIT: usize = 6;

/// Bounded sorted category summary for deferred tools visible to one caller.
pub fn deferred_category_summary(tools: &BTreeSet<String>) -> Vec<String> {
    let mut categories = BTreeSet::new();
    let mut mcp_servers = BTreeSet::new();
    for name in tools {
        if let Some(rest) = name.strip_prefix("mcp.") {
            categories.insert("mcp".to_owned());
            if let Some((server, _)) = rest.split_once('.') {
                mcp_servers.insert(server.to_owned());
            }
            continue;
        }
        if name.starts_with("plugin.") {
            categories.insert("plugin".to_owned());
            continue;
        }
        let meta = company_tool_meta(name);
        if meta.exposure == ToolExposure::Deferred && !meta.category.trim().is_empty() {
            categories.insert(meta.category);
        }
    }
    let mut summary: Vec<String> = categories.into_iter().collect();
    if !mcp_servers.is_empty() {
        let names: Vec<String> = mcp_servers
            .into_iter()
            .take(SUMMARY_MCP_SERVERS_LIMIT)
            .collect();
        summary.push(format!("mcp 服务器：{}", names.join("、")));
    }
    summary
}

pub fn tool_search_meta() -> ToolMeta {
    ToolMeta::direct("tool")
        .with_keywords(&["工具", "搜索", "发现", "加载", "tool", "search", "discover"])
        .with_guidance(
            "需要低频/延迟工具时用 tool_search(query=...)，命中工具会自动加载并在下一步可调用。",
        )
}

/// Execution capabilities for a company tool, merged with its risk.
pub fn company_tool_capabilities(name: &str, risk: ToolRisk) -> ToolCapabilities {
    let mut capabilities = ToolCapabilities::from_risk(risk);
    if matches!(
        name,
        "company.asset.query"
            | "company.department.query"
            | "company.github.query"
            | "company.task.query"
            | "company.task.match"
            | "company.memory.query"
            | "company.skill.search"
            | "company.skill.read_file"
            | "company.skill.source.query"
            | "developer.file.list"
            | "developer.file.read"
            | "developer.code.search"
            | "developer.job.output"
            | "developer.job.list"
            | "tool_search"
    ) {
        capabilities.concurrency = ToolConcurrency::ParallelSafe;
    }
    capabilities.timeout_ms = match name {
        "company.asset.query"
        | "developer.file.list"
        | "developer.file.read"
        | "developer.code.search" => Some(30_000),
        "company.github.query"
        | "company.github.write"
        | "developer.terminal.open"
        | "developer.terminal.send"
        | "developer.terminal.close"
        | "developer.terminal.list" => Some(60_000),
        "developer.shell" => Some(120_000),
        "tool_search" => Some(5_000),
        _ => None,
    };
    if matches!(
        name,
        "developer.shell"
            | "developer.job.kill"
            | "developer.terminal.open"
            | "developer.terminal.send"
            | "developer.terminal.close"
            | "tool_search"
    ) {
        capabilities.supports_cancel = true;
    }
    if matches!(name, "developer.shell" | "developer.terminal.send") {
        capabilities.streaming = true;
    }
    capabilities.scope = if capabilities.read_only {
        ToolScope::Read
    } else {
        ToolScope::Write
    };
    capabilities
}

use pg_tool_api::{ToolCapability, ToolContent, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, Tool, ToolCall, ToolRegistry};

use super::permission_policy::PermissionAccess;
use super::permission_tool::CompanyPermissionContext;

pub(super) fn register_tool<T>(
    runtime: &mut ToolRegistry<CompanyPermissionContext, PermissionAccess>,
    tool: T,
) where
    T: Tool<CompanyPermissionContext> + 'static,
{
    let meta = company_tool_meta(tool.name());
    let _ = runtime.register(MetaTool { inner: tool, meta });
}

struct MetaTool<T> {
    inner: T,
    meta: ToolMeta,
}

impl<T> Tool<CompanyPermissionContext> for MetaTool<T>
where
    T: Tool<CompanyPermissionContext>,
{
    type Args = T::Args;
    type Output = T::Output;

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self, ctx: &ListToolsContext) -> String {
        self.inner.description(ctx)
    }

    fn schema(&self, ctx: &ListToolsContext) -> serde_json::Value {
        self.inner.schema(ctx)
    }

    fn risk(&self) -> pg_agent_core::ToolRisk {
        self.inner.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        self.inner.capability()
    }

    fn meta(&self) -> ToolMeta {
        self.meta.clone()
    }

    fn capabilities(&self) -> ToolCapabilities {
        let mut capabilities = company_tool_capabilities(self.inner.name(), self.inner.risk());
        let inner = self.inner.capabilities();
        capabilities.read_only = inner.read_only;
        capabilities.destructive = inner.destructive;
        capabilities.scope = inner.scope;
        if capabilities.timeout_ms.is_none() {
            capabilities.timeout_ms = inner.timeout_ms;
        }
        if inner.concurrency == pg_tool_api::ToolConcurrency::ParallelSafe {
            capabilities.concurrency = inner.concurrency;
        }
        if inner.supports_cancel {
            capabilities.supports_cancel = true;
        }
        if inner.streaming {
            capabilities.streaming = true;
        }
        capabilities
    }

    fn output(&self) -> ToolOutputSpec {
        self.inner.output()
    }

    fn should_list(&self, ctx: &ListToolsContext) -> bool {
        self.inner.should_list(ctx)
    }

    fn parse_args(&self, arguments: serde_json::Value) -> pg_agent_core::AgentResult<Self::Args> {
        self.inner.parse_args(arguments)
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: Self::Args,
    ) -> pg_agent_core::AgentResult<Self::Output> {
        self.inner.execute(ctx, call, args)
    }

    fn render(&self, arguments: &serde_json::Value, output: &str) -> Vec<ToolContent> {
        self.inner.render(arguments, output)
    }
}
