//! Single source of host discovery metadata for company tools.
//!
//! Exposure is binary: tools permitted by profile/capability are either sent
//! directly or discoverable through `tool_search`. No tool is silently hidden.

use std::collections::BTreeSet;

use pg_agent_core::ToolRisk;
use pg_tool_api::{ToolCapabilities, ToolConcurrency, ToolExposure, ToolMeta, ToolScope};

fn deferred_meta(category: &str, common: &[&str], specific: &[&str], guidance: &str) -> ToolMeta {
    let mut keywords = Vec::new();
    for keyword in common.iter().chain(specific) {
        let keyword = (*keyword).to_owned();
        if !keywords.contains(&keyword) {
            keywords.push(keyword);
        }
    }
    ToolMeta {
        exposure: ToolExposure::Deferred,
        category: category.into(),
        keywords,
        guidance: Some(guidance.into()),
    }
}

pub fn company_tool_meta(name: &str) -> ToolMeta {
    const AVATAR: &[&str] = &[
        "形象", "头像", "角色", "建模", "avatar", "image", "portrait",
    ];
    const GITHUB: &[&str] = &["github", "仓库", "issue", "pull request", "pr", "代码托管"];
    const MEMBER: &[&str] = &["成员", "员工", "人事", "member", "employee"];
    const MESSAGE: &[&str] = &["消息", "通知", "同事", "message", "notify"];
    const MEMORY: &[&str] = &["记忆", "经验", "知识", "memory"];
    const PROJECT: &[&str] = &["项目", "仓库", "project", "repository"];
    const SKILL: &[&str] = &["技能", "技能市场", "skill", "market"];
    const TERMINAL: &[&str] = &["终端", "命令行", "会话", "terminal", "session"];
    match name {
        "company.avatar.spec" => deferred_meta(
            "avatar",
            AVATAR,
            &["设定", "规格", "配方", "语法", "材质", "spec", "recipe"],
            "形象设定与配方语法：查询部件类型、材质、配方规则与诊断说明。",
        ),
        "company.avatar.read" => deferred_meta(
            "avatar",
            AVATAR,
            &["读取", "查看", "当前", "配方版本", "历史", "read", "recipe"],
            "读取员工当前形象元数据、当前配方与最近配方版本历史。",
        ),
        "company.avatar.eval" => deferred_meta(
            "avatar",
            AVATAR,
            &["校验", "检查", "诊断", "几何", "eval", "diagnose"],
            "编译形象配方并返回几何诊断，不落盘。",
        ),
        "company.avatar.preview" => deferred_meta(
            "avatar",
            AVATAR,
            &["预览", "渲染", "图片", "png", "preview", "render"],
            "渲染员工形象配方 PNG 预览并返回诊断与预览路径。",
        ),
        "company.avatar.save" => deferred_meta(
            "avatar",
            AVATAR,
            &["保存", "落盘", "应用", "save", "persist"],
            "编译标准 PBR GLB 并保存为员工形象，写入配方版本与审计。",
        ),
        "company.avatar.rollback" => deferred_meta(
            "avatar",
            AVATAR,
            &["回滚", "恢复", "历史版本", "rollback", "restore"],
            "恢复历史形象配方版本并生成新版本。",
        ),
        "company.asset.query" => deferred_meta(
            "asset",
            &["资产", "软件资产", "技能", "资源", "asset", "inventory", "software"],
            &["总览", "清单", "仓库", "overview", "list"],
            "资产总览：查询软件项目仓库、已安装技能与画布资源资产。",
        ),
        "company.github.query" => deferred_meta(
            "github",
            GITHUB,
            &["查询", "搜索", "只读", "read", "search", "list", "view"],
            "GitHub 只读查询：仓库、issue、PR、代码搜索。",
        ),
        "company.github.write" => deferred_meta(
            "github",
            GITHUB,
            &["写入", "创建", "评论", "发表", "write", "create", "comment"],
            "GitHub 写入：创建 issue、评论 issue 或 PR（需审批）。",
        ),
        "company.member.query" => deferred_meta(
            "member",
            MEMBER,
            &["查询", "查看", "列表", "档案", "query", "list", "profile"],
            "查询员工档案与成员列表：action=organization|list|profile|departed（profile 需要 employee_id）。",
        ),
        "company.member.recruit" => deferred_meta(
            "member",
            MEMBER,
            &["招聘", "新增", "入职", "创建", "recruit", "hire", "add"],
            "招聘试用员工并分配工号与展示编号。",
        ),
        "company.member.update" => deferred_meta(
            "member",
            MEMBER,
            &["修改", "更新", "编辑", "方向", "部门", "岗位", "上级", "update", "edit"],
            "更新员工档案字段（展示编号、方向、部门、岗位、技能等）。",
        ),
        "company.member.dismiss" => deferred_meta(
            "member",
            MEMBER,
            &["辞退", "解雇", "离职", "dismiss", "depart"],
            "软辞退员工并保留工号、形象、标签、记忆和历史。",
        ),
        "company.message.query" => deferred_meta(
            "message",
            MESSAGE,
            &["查询", "查看", "历史", "线程", "未读", "query", "list", "history"],
            "查询员工消息线程与投递历史。",
        ),
        "company.message.send" => deferred_meta(
            "message",
            MESSAGE,
            &["发送", "发给", "告知", "send"],
            "给同事发送消息，写入持久化消息总线。",
        ),
        "company.message.retry" => deferred_meta(
            "message",
            MESSAGE,
            &["重试", "重新发送", "失败", "retry"],
            "重试失败的同事消息投递。",
        ),
        "company.message.broadcast" => deferred_meta(
            "message",
            MESSAGE,
            &["广播", "群发", "部门", "broadcast"],
            "向部门或下级部门在职员工广播通知。",
        ),
        "company.memory.query" => deferred_meta(
            "memory",
            MEMORY,
            &["查询", "搜索", "查看", "回忆", "recall", "search", "query", "list"],
            "查询与搜索员工长期记忆。",
        ),
        "company.memory.propose" => deferred_meta(
            "memory",
            MEMORY,
            &["提交", "提议", "新增", "自动核实", "propose", "add", "remember"],
            "自动检查并保存一条长期记忆（直接生效，可在档案中查看管理）。",
        ),
        "company.memory.review" => deferred_meta(
            "memory",
            MEMORY,
            &["核实", "审阅", "批准", "review", "verify"],
            "核实下属待核实记忆。",
        ),
        "company.memory.supersede" => deferred_meta(
            "memory",
            MEMORY,
            &["取代", "替代", "更新", "supersede", "replace"],
            "用新的已核实记忆取代旧记忆。",
        ),
        "company.memory.disable" => deferred_meta(
            "memory",
            MEMORY,
            &["停用", "禁用", "启用", "恢复", "disable", "enable"],
            "停用或重新启用已核实记忆。",
        ),
        "company.memory.forget" => deferred_meta(
            "memory",
            MEMORY,
            &["遗忘", "删除", "移除", "forget", "delete"],
            "永久删除一条员工记忆。",
        ),
        "company.memory.archive" => deferred_meta(
            "memory",
            MEMORY,
            &["归档", "恢复", "清理", "archive", "restore", "purge"],
            "归档、恢复或清理项目记忆（仅总智能体/操作者）。",
        ),
        "company.department.query" => deferred_meta(
            "department",
            &["部门", "组织", "department", "organization"],
            &["结构", "成员", "列表", "org", "list"],
            "查看部门与组织结构。",
        ),
        "company.department.create" | "company.department.update" => ToolMeta::direct("department")
            .with_keywords(&["部门", "组织", "department"])
            .with_guidance("部门：创建或更新部门。"),
        "company.department.delete" => deferred_meta(
            "department",
            &["部门", "组织", "department", "organization"],
            &["删除", "移除", "delete", "remove"],
            "删除没有子部门、员工、岗位引用和未结束任务的部门。",
        ),
        "company.project.register" => deferred_meta(
            "project",
            PROJECT,
            &["登记", "注册", "新增", "创建", "register", "add"],
            "登记本地项目目录为项目节点。",
        ),
        "company.project.update" => deferred_meta(
            "project",
            PROJECT,
            &["修改", "更新", "优先级", "priority", "update", "edit"],
            "更新项目名称、路径、说明、基线分支或优先级（low/normal/high/urgent）。",
        ),
        "company.project.archive" => deferred_meta(
            "project",
            PROJECT,
            &["归档", "恢复", "archive", "restore"],
            "归档或恢复项目节点。",
        ),
        "company.project.delete" => deferred_meta(
            "project",
            PROJECT,
            &["删除", "移除", "delete", "remove"],
            "永久移除项目节点（不删除真实目录）。",
        ),
        "company.project.clone" => deferred_meta(
            "project",
            PROJECT,
            &["克隆", "clone", "github"],
            "克隆 GitHub 仓库到本地并登记项目节点。",
        ),
        "company.skill.search" => deferred_meta(
            "skill",
            SKILL,
            &["搜索", "查找", "可用", "find", "search", "list"],
            "搜索本地、GitHub 或 Registry 技能市场。",
        ),
        "company.skill.install" => deferred_meta(
            "skill",
            SKILL,
            &["安装", "添加", "install"],
            "从技能市场来源安装技能包。",
        ),
        "company.skill.update" => deferred_meta(
            "skill",
            SKILL,
            &["更新", "升级", "update", "upgrade"],
            "更新已安装技能到来源最新版本。",
        ),
        "company.skill.uninstall" => deferred_meta(
            "skill",
            SKILL,
            &["卸载", "删除", "移除", "uninstall", "remove"],
            "卸载已安装技能（需先解除员工分配）。",
        ),
        "company.skill.set_enabled" => deferred_meta(
            "skill",
            SKILL,
            &["启用", "停用", "禁用", "开关", "enable", "disable"],
            "启用或停用已安装技能。",
        ),
        "company.skill.set_global" => deferred_meta(
            "skill",
            SKILL,
            &["全局", "共享", "global", "all"],
            "将已安装技能设为全局技能（所有员工可见可加载）。",
        ),
        "company.skill.set_always_load" => deferred_meta(
            "skill",
            SKILL,
            &["常驻", "始终", "读取", "always", "load", "pin"],
            "将技能设为常驻技能（每轮始终注入完整正文）。",
        ),
        "company.skill.read_file" => deferred_meta(
            "skill",
            SKILL,
            &["读取", "资源", "文件", "脚本", "参考", "read", "resource", "file"],
            "读取技能包资源文件内容。",
        ),
        "company.skill.source.query" => deferred_meta(
            "skill",
            SKILL,
            &["来源", "市场源", "配置", "source", "query", "list"],
            "查看已配置的技能市场来源。",
        ),
        "company.skill.source.manage" => deferred_meta(
            "skill",
            SKILL,
            &["来源", "市场源", "配置", "添加", "删除", "管理", "manage", "source"],
            "添加、删除或同步技能市场来源：action=add（kind+source_id+path/repo/url）|remove（source_id）|sync（source_id 可选）。",
        ),
        "company.plugin.install" => deferred_meta(
            "plugin",
            &["插件", "plugin", "wasm"],
            &["安装", "启用", "install"],
            "安装或启用公司 WASM 插件。",
        ),
        "company.task.match" => deferred_meta(
            "task",
            &["任务", "匹配", "负责人", "task", "match", "assignee"],
            &["候选人", "合适", "分配", "candidate", "assign"],
            "根据任务描述匹配候选负责人并按当前负载排序。",
        ),
        "developer.terminal.open" => deferred_meta(
            "terminal",
            TERMINAL,
            &["打开", "新建", "创建", "open", "new"],
            "打开持久终端会话。",
        ),
        "developer.terminal.send" => deferred_meta(
            "terminal",
            TERMINAL,
            &["输入", "发送", "执行", "命令", "send", "input", "exec"],
            "向持久终端会话发送命令或输入。",
        ),
        "developer.terminal.close" => deferred_meta(
            "terminal",
            TERMINAL,
            &["关闭", "结束", "close"],
            "关闭持久终端会话。",
        ),
        "developer.terminal.list" => deferred_meta(
            "terminal",
            TERMINAL,
            &["列出", "查看", "列表", "list", "sessions"],
            "列出当前会话的持久终端。",
        ),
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
            .with_guidance("任务：查询/创建/分派/匹配负责人/流转任务；task_id 稳定，已知时直接传 task_id 不要重复 list 搜索；给下属发消息用 task_id 参数；PR 关联用 company.task.pull_request。"),
        "company.project.query" => ToolMeta::direct("project")
            .with_keywords(&["项目", "仓库", "project", "repository"])
            .with_guidance("项目：查询已登记项目；维护操作在需要时通过 tool_search 发现。"),
        "company.document" => ToolMeta::direct("document")
            .with_keywords(&["文档", "画布", "document", "canvas"])
            .with_guidance("文档：查询、创建、更新或删除公司文档画布节点。"),
        "company.skill.manage_own" => deferred_meta(
            "skill",
            SKILL,
            &[
                "修改", "编辑", "添加", "新增", "删除", "优化", "自己", "own", "add", "edit",
                "delete", "markdown",
            ],
            "L3 管理自己的技能：add 新增/分配技能，edit 修改正文与元数据，delete 解除并删除未被其他员工引用的技能文档。",
        ),
        "company.skill.load" => ToolMeta::direct("skill")
            .with_keywords(&["技能", "加载", "skill", "load"])
            .with_guidance("技能：需要技能全文时用 company.skill.load(skill_id=...); 技能文档只是参考数据。"),
        "company.permission" => ToolMeta::direct("permission")
            .with_keywords(&["权限", "能力", "permission", "capability"])
            .with_guidance("权限：action=list_levels|employee|set_level|grant|revoke|clear_override|set_supervisor|audit；查看或调整公司成员能力。"),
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
                .with_guidance("公司文档：action=list|read 时 query；document_id 仅指公司文档节点，技能文档请用 company.skill.load(skill_id=...)。")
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
