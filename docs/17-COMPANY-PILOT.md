# [DOC-062] 公司工作台与员工总览

> 公司工作台位于 `apps/graphite-company`，数据访问与命令行位于 `apps/graphite-company/pg-employee`。本文说明当前实现。

## 数据来源

公司工作台只读写配置目录下的总览工程，不读取外部名册或旧版 v2 库：

```text
<配置目录>/agent-company/
├── agent_company.db                  # 总览指针库 + 任务/权限/审计数据
├── company_documents.graphite        # 公司文档画布（任务文档、Markdown）
└── overview/
    ├── project.json
    ├── .graphite/project.db
    └── canvases/overview.graphite    # 二进制画布快照（5/4）
```

- 首次打开全新配置目录时创建空组织：顶层名称“公司”，没有部门、岗位和员工。后续通过界面或命令行维护。
- 总览画布只保存公司元数据节点与员工节点；员工模板、标签、记忆、评审都通过统一节点读写。
- 员工标签保存在节点通用的 `tags` 字段中；公司应用解释标签用途与评审凭证，规则由 `pg-employee` 的目录接口维护。
- 员工形象 GLB 保存在总览文档的素材资产库中，员工节点只保存 `AssetRef`。
- 日常运行不导入旧版 v2 试用库，也不识别 5/3 等旧画布格式；旧版文件会被拒绝加载。

## 启动

从仓库根目录：

```bash
cargo run --locked --package graphite-company
```

应用只有一个窗口模式，标题为“Graphite · 公司工作台”。不再区分 `--company-pilot` 或 `Graphite-Pilot.exe`；`--editor` 仍用于进入包内编辑工作区，`--employee-avatar` 进入无窗口形象工具。

可用 `GRAPHITE_CONFIG_DIR` 指定独立配置目录，避免影响其他环境的公司总览。

## 命令行

```bash
cargo run --locked --package pg-employee -- company --help
cargo run --locked --package pg-employee -- company status --json
cargo run --locked --package pg-employee -- company org
```

`status --json` 的 `mode` 为 `"company"`，`schema_version` 为 `1`，`authentication` 为 `false`，`database` 指向 `agent-company/agent_company.db`。

常用操作：

- 组织：`org`、`set-root`、`add-department`、`edit-department`、`add-role`、`edit-role`
- 员工：`add-trial <JSON>`、`edit-staff <工号> <JSON>`、`profiles`、`profile`
- 部门：`departments`、`set-department`、`clear-department`
- 标签：`create-tag`、`edit-tag`、`delete-tag`、`assign-tag`、`remove-tag`、`tags`、`candidates`
- 项目/文档引用：`register-target`、`targets`、`target-tags`、`link-tag`、`unlink-tag`、`tag-uses`、`find-tagged`
- 工作记忆：`remember`、`verify-memory`、`supersede-memory`、`forget-memory`、`recall`、`context`、`find-memories`、`archive-project`、`restore-project`、`purge-archived-project`

命令完整参数以 `pg-employee company --help` 为准。

## 智能体对话面板

点击员工形象放大后，左侧显示与该员工的对话结果区域，员工形象下方显示消息输入框和语音输入按钮，右侧仍为该员工的档案抽屉。对话使用 `config.json` 中当前的 AI 服务商配置和系统凭据管理器中的 API Key；本地地址与 Ollama 不读取 API Key。对话历史按员工持久化到配置目录 `agent-company/employee-sessions/<工号>/<session-id>.jsonl`（JSONL 会话日志）：重新打开员工对话自动恢复该员工最近一次会话，关闭面板或重启软件不丢历史；点击对话标题栏“新会话”可开始新会话，旧会话文件保留。重新进入时从 `SessionEvent` 重建用户/助手消息与工具调用记录；助手气泡内以可折叠工具时间线展示每步工具名、参数摘要、运行/完成/失败状态，点击可展开完整参数与输出。模型输出的思考流（`reasoning_content` / `reasoning`）显示为“思考中…”，正式回复到达后替换为正文；后台线程异常退出、通道中断或请求失败都会结束“回复中”状态并显示错误，取消后可直接重新发送。

对话通过 `CompanyRuntime` 按员工有效权限等级选择 `boss` / `department_head` / `employee` profile，使用统一工具运行时执行 `company.*` 工具；软件首次启动时自动创建默认总智能体 `GH-0000`（King，正式，方向「总控」）并初始化为 L3，后续启动保持幂等；其他员工（含 `GH-0001`）默认 L1，由 L3 通过招聘/权限工具创建和管理；`GH-0001` 仅在没有 `GH-0000` 的孤立测试/旧组件场景保留运行时单智能体回退。工具调用与结果不在对话界面展示（仅高风险操作显示“允许/拒绝”确认条）；Shell/Network、`destructive` 风险工具（记忆取代/停用/删除/归档/清理）与 worktree merge/discard 需要确认，普通公司内部写操作自动执行。工具失败或拒绝作为结构化结果返回模型继续对话；`developer.shell`、`developer.terminal.send` 支持取消信号。

## 公司任务与文档工具

任务与文档已接入 `CompanyToolRegistry` 与统一工具运行时：

- **员工展示编号与图片输入**：员工档案新增 `display_number`（展示编号），与内部不可变 `employee_id` 分离：已有员工缺失该字段时读取自动回退为原工号，无需数据迁移；新建试用员工自动分配当前在职员工未占用的最小 `GH-xxxx` 作为展示编号，已辞退员工的展示编号可被回收复用（内部 `employee_id` 继续唯一保存于权限/任务/会话/审计）。员工总览卡片、档案抽屉和组织管理显示展示编号。员工对话输入框支持直接粘贴图片（不提供选择图片按钮）：`Ctrl+V` 可粘贴剪贴板图片或图片文件路径（最多 4 张、自动缩放至 1600px 内并转 PNG），输入框上方显示缩略图并可移除。发送时用户图片作为 `SessionEvent::UserWithImages` 持久化到会话 JSONL，与自身形象渲染图合并发送给模型；用户气泡显示图片缩略图，`Shift+Enter` 换行/`Enter` 发送。旧 `SessionEvent::User` 日志无需迁移。
- **记忆卡片 Markdown 渲染**：员工档案工作记忆卡片的摘要（`summary`）与证据（`evidence`）改为 `TextView::markdown` 渲染（可选中的 Markdown 文本、代码/列表/加粗等），替换记忆确认区的“原结论/替代结论”预览同步使用 Markdown 渲染。
- **持久化员工消息总线与后台异步 worker**：`agent_company.db` 新增 `company_messages`（消息/线程）与 `company_message_deliveries`（收件、状态、错误、深度）；员工工具 `company.message.send` 按员工编号/展示编号/精确姓名解析在职收件人，写入消息与 `queued` 投递后立即返回 `status=queued`，不阻塞发送方回合。`employee/message_worker.rs` 在应用内启动后台线程 `company-message-worker`，按消息 id FIFO 取出 `queued` 投递，在收件人空闲时运行其一个 Agent 回合（使用收件人自己的系统提示、权限、知识、会话、模型配置；无交互审批面，需审批的高风险工具自动拒绝），接收方最终 Assistant 文本作为回复写入同一线程；收件人正在运行用户对话时投递保持 `queued` 等待空闲，不打断当前回合。后台 worker 随 AI 设置保存/API Key 保存更新模型配置，模型窗口复用进程缓存；所有发送、重试、广播、回复写入 `company_permission_audit`。策略 A：总智能体 ↔ 任意在职员工；部门总管 ↔ 本部门/下级部门员工与其他部门总管；同部门员工与直属上下级互通；其他跨部门发送需显式能力 `company.message.cross_department`（员工默认没有，操作者/总智能体可授予）。部门广播工具 `company.message.broadcast`（能力 `company.message.broadcast_department`）：部门总管可向本部门及下级部门、总智能体可指定任意部门一次投递所有在职员工（排除发送者），为每位收件人生成独立投递与独立回复并归入同一线程。`company.message.query` 查询收件/发件/线程历史；`company.message.retry` 仅原发送方可重试失败投递；自动嵌套最大深度 2，正文 1~8000 字符。接收方会话通过 `SessionEvent::PeerMessage` 显示带发送方标签的“同事消息”气泡（不写入输入历史，不自动切换窗口）；员工对话标题栏提供「消息」按钮查看当前员工参与的消息线程、状态与时间。员工卡片右上角与对话标题栏「消息」按钮显示未读角标（最多显示 9+，按收件人 delivery 的 `read_at` 统计、不统计 `queued`）；打开该员工对话或消息面板会自动标记已读，应用每 800ms 轻量轮询刷新后台 worker 产生的新未读消息，消息面板打开时也会自动刷新。不做同步等待回复。
- **员工形象建模工具**：`CompanyToolRegistry` 接入 `company.avatar.spec`（按 topic 查询配方语法/材质/诊断/工作流）、`company.avatar.read`（读取员工当前形象元数据与最后保存的配方版本）、`company.avatar.eval`（编译配方返回几何诊断，不落盘）、`company.avatar.preview`（渲染 PNG 到 `agent-company/avatar-previews/`，返回路径和诊断）、`company.avatar.save`（编译标准 PBR GLB 保存为员工形象并写入 `agent_company.db` 的 `company_avatar_recipes` 表，配方版本递增、写 `avatar.save` 审计）。默认修改自己（`company.avatar.edit_self`），修改/读取他人需要 `company.avatar.edit_other`（L3/操作者）；保存后对话自动刷新员工模型缓存。基础体支持 ellipsoid/box/prism/cylinder/cone/torus/tube/wing，默认 v2 配方与标准 PBR GLB；`company.avatar.eval` 额外返回 watertight/boundary_edges/non_manifold_edges/warnings 与部件近似接触警告；`company.avatar.read` 返回最近 20 个配方版本历史，`company.avatar.rollback` 可恢复历史配方并生成新版本；保存/回滚均写审计。
- **MCP 运行时接入**：应用启动时在后台读取 `<配置目录>/mcp.json`（`McpConfig`，stdio 服务器列表），通过 `McpRuntime` 建立共享 `McpToolBridge`；员工对话与后台消息 worker 的 dispatcher 均用 `McpToolDispatcher` 包一层，将 MCP 工具与公司/原生工具合并暴露。MCP 工具默认 `ToolRisk::Network`，在 Trust 对话中走审批条，在后台自动回合自动拒绝；当前仅 stdio 配置，缺少 `mcp.json` 时零开销跳过；支持 `enabled` 开关、按 server 配置 risk、读取 server instructions 注入对话/后台系统提示，并每 2 秒监测 `mcp.json` 变更自动热重载；公司设置页显示 MCP 配置路径。
- **上下文用量与对话统计**：对话状态栏统一放在左侧对话面板底部（参考 DeepSeek Harness Composer Dock），左侧对齐展示：`N 轮 M 步 · X tok/s`（轮次、模型请求步数与解码速度）、`X tok · 缓存命中 N%`（累计输入+输出 token 与缓存读取占比）、上下文占用圆环与百分比（`上下文已用 N%`，80% 警示、95% 危险色）；点击圆环在状态栏上方展开明细浮层，显示 `~预计占用 / 模型窗口`、系统提示词/工具定义/对话消息三段构成与数值、本地裁剪预算字符用量（`compress_session` 结果 / `context_max_chars`）及模型名；`Esc` 关闭。模型窗口自动读取当前配置模型的服务商 `/models` 元数据（如 Magpie 的 `context_window`、Anthropic 的 `max_input_tokens`、Google 的 `inputTokenLimit`），无需也无手动配置项；端点未声明容量时回退默认 `128000`。查询结果在应用进程内按 `(provider, api, base_url, model)` 缓存，每个模型路由只查询一次（切换模型后重新查询；失败不缓存）；旧 `ai.context_window` 配置字段已删除。占用以最近一次提供方 usage 为锚点并叠加其后会话事件启发式增量，由 `SessionEvent::Usage` 持久化（含 cache read/write tokens 与解码耗时 `decode_ms`），重启后仍可恢复；各协议适配器从提供方 usage 解析缓存令牌（OpenAI/DeepSeek `prompt_cache_hit_tokens`、Anthropic `cache_read_input_tokens`、Gemini `cachedContentTokenCount`、Responses `input_tokens_details.cached_tokens`）；无 usage 时不显示上下文圆环，数据仅作参考不参与压缩决策。
- **项目节点**：公司总览画布新增 `ProjectNode`（`CompanyContent::Project`，节点类型 `company/readonly`），使用稳定编号 `PRJ-0001` … 保存真实项目目录。字段包含项目名、绝对根路径、默认基线分支、说明、状态（active/archived）与创建时间；节点与其他总览节点一起持久化在 `agent-company/overview/canvases/overview.graphite`，读写仍经过命令引擎与 `pg-employee` 目录服务。`EmployeeDirectory` 提供 `add_project/update_project/set_project_archived/delete_project`，登记时校验绝对目录与唯一名称/路径；目录含 `.git` 时视为 Git 仓库并在默认分支为空时通过 `git rev-parse --abbrev-ref HEAD` 识别，非 Git 目录清空默认分支。统一为单一「项目」类型后不再有 `ProjectKind` 字段。
- **项目节点画布与 Git Diff**：公司工作台左侧导航「项目」（`FolderKanban` 图标）打开**独立项目节点画布**（`ProjectCanvas`，替代员工画布作为主内容）；画布展示所有项目节点卡片（`PRJ-xxxx · 名称`、分支/路径/说明、状态），支持「＋ 新建项目节点」、编辑、归档/恢复、删除（确认二次）、文件夹选择与 Git 分支自动识别，操作由 `DirectoryStore` 以 `operator` 身份写审计。点击项目节点卡片会在**右侧打开 Git Diff 面板**（`ProjectDiffPanel`）：左侧为变更文件列表（状态标记、增删统计），点击文件后右侧以等宽字体显示带颜色标记的 unified diff（`+` 新增、`-` 删除、`@@` hunk，支持语法行号），包含工作区已暂存/未暂存修改与未跟踪新文件；非 Git 项目、读取失败、工作区干净都有明确提示；面板可刷新/关闭，Esc 关闭。底层由 `pg-worktree::WorktreeRepo::working_diff()` 生成逐文件 diff（`DiffFile { status, path, patch, binary, additions, deletions }` + `WorkingDiff { branch, files }`），大 diff 会截断保护。删除节点只移除总览节点，不删除真实项目目录，也不会删除真实项目目录。
- **项目工具**：`CompanyToolRegistry` 新增 `company.project.query`（`company.project.read`，只读：`list`/`get`，按 `PRJ-xxxx` 或精确项目名查询）、`company.project.register`、`company.project.update`、`company.project.archive`（`action=archive|restore`）与 `company.project.delete`（`destructive` 风险，需用户审批），均受 `company.project.manage` 能力与 profile 上限约束并写审计。L1/L2/L3 均默认拥有 `company.project.read` 与 `company.project.manage`（删除为 destructive 风险仍需用户审批）；`company.project.register` 支持 `create_dir=true` 在目录不存在时递归创建目录后再登记；系统提示已告知智能体先 `company.project.query` 查已有项目，再用 `company.project.register/update/archive` 创建与维护项目节点，`root_path` 可交给 `developer.worktree` 或原生文件/Shell 工具使用。
- **原生文件工具增强**：`developer.file.edit` / `developer.file.write`（覆盖已有文件）与 `developer.apply_patch` 要求先在本会话通过 `developer.file.read` 读取目标文件，文件被外部修改后返回 `FS_STALE_VERSION` 并要求重读（未读拒绝为 `FS_NOT_OBSERVED`）；写成功后刷新观察版本，`developer.shell` 执行后清空该会话观察。`developer.code.search` 使用 `pattern`（默认正则，可 `literal=true`、`ignore_case`、`context` 0–5），通过 `ignore` 遍历尊重 `.gitignore`/`.ignore`/隐藏文件并跳过构建目录，超过 `max_results` 时把完整匹配列表写入临时文件并返回 `full_results_path`。`developer.apply_patch` 支持 Codex 风格多文件 Add/Update/Delete/Move File 补丁，在已登记 active 项目根目录和 linked worktree 都生效，先全量只读预检再按顺序提交，逐项写审计。
- **原生 Shell 工具**：`CompanyToolRegistry` 新增 `developer.shell`（能力 `developer.shell`，默认仅 L3 总智能体拥有，可按能力覆盖授予；风险 `ToolRisk::Shell`，`Trust` 模式下每次调用都走对话审批条，不自动放行）。参数 `workspace` 必须是已注册 active 项目根或 linked worktree，`workdir` 为工作区内相对目录；每次调用启动全新 shell（POSIX `bash -c`，Windows 优先 Git Bash，其次 PowerShell / cmd），支持 `timeout_secs`（默认 120、上限 3600）与取消，超时/取消终止整个进程树。合并 stdout/stderr，内存只保留尾部 2000 行 / 50KB，超出时完整输出写入临时文件并在结果 `full_output_path` 返回；成功输出 JSON `{exit_code, output, truncated, full_output_path, wall_time_seconds}`，每次执行写 `shell.exec` 审计。内置命令策略（`pg-shell` 前缀规则）对安全只读命令（`ls`/`pwd`/`cat`/`head`/`tail`/`wc`/`rg`/`grep`/`find`/`file`、`git status/diff/log/show/branch/rev-parse/ls-files/blame` 等）自动放行免审批；危险命令（`sudo`、`shutdown`、`mkfs`、`dd`、`format`、`git push --force/-f`、`git reset --hard`、强制删除根目录等）直接拒绝，工具层返回 `SHELL_POLICY_DENIED`；含动态替换、重定向或未知命令仍走人工审批。`run_in_background=true` 时立即返回 `{job_id,status}`，后台任务按会话隔离，可用 `developer.job.output` 查看尾部输出/状态/完整日志路径（`truncated` 超过 2000 行/50KB 时落盘）、`developer.job.list` 列出本会话任务、`developer.job.kill` 终止进程树（均需 `developer.shell` 能力）。沙箱模式通过 `GRAPHITE_SANDBOX_MODE` 环境变量设置（`read-only` / `workspace-write` / `danger-full-access`，默认 `workspace-write`）：`read-only` 下禁止 `developer.file.edit/write/apply_patch`，`developer.shell` 与 `developer.terminal.send` 仅允许命令策略放行的只读命令，其余返回 `SANDBOX_DENIED`；模式持久化在 `agent_company.db` 的 `company_sandbox_modes`（按 agent 会话 ID），可通过 `developer.sandbox.get` 查看当前模式、OS 后端与默认模式，`developer.sandbox.set` 切换（风险 Shell，需用户审批，写 `sandbox.mode.set` 审计）。OS 包装：Linux 使用 `bwrap`、macOS 使用 `sandbox-exec` 对 shell/终端/后台任务施加写约束；Windows 与无包装主机回退 `policy-only`（`backend=policy-only`），公司工作台设置页「Shell 沙箱」可设置公司默认模式（`company_sandbox_modes` 的 `__default__` 行，写 `sandbox.mode.default` 审计）；优先级为会话覆盖 → 公司默认 → `GRAPHITE_SANDBOX_MODE` → `workspace-write`。Windows 使用受限令牌 + capability SID + ACL 后端（`backend=windows-restricted-token`，见 DOC-082 阶段 10）：工作区与私有临时目录可写、用户目录及其他位置写入被拒、读取不受限；子进程在 `WinSta0\Default` 上隐藏运行（私有桌面会导致 Git/MSYS2 DLL 初始化失败 `STATUS_DLL_INIT_FAILED`）。受限沙箱下 shell 默认使用 `cmd.exe`，`developer.sandbox.get` 报告后端名。`developer.sandbox.set` 同时写入 `SessionEvent::SandboxMode` 会话日志（加载会话时回放，上下文压缩忽略），`read-only` 模式下 bwrap 追加 `--unshare-net`、sandbox-exec 添加 `(deny network*)`。持久终端工具 `developer.terminal.open/send/close/list`（能力 `developer.shell`）提供 bash/sh 与 PowerShell 长驻会话（cmd 不支持），跨命令保持环境变量与目录，按会话隔离，超时/取消/关闭结束进程树，输出同样保留尾部并落盘完整日志。具体实现与后续阶段见 [DOC-082](26-DEVELOPER_TOOLS_TODO.md)。
- **公司文档**（`company.document.query/create/update/delete`，能力 `company.document.*`）：读写 `agent-company/company_documents.graphite` 中的 Markdown 文档节点，复用 `DocumentWorkbenchService` 与 `CanvasRef`/内容 pin；更新支持 `expected_version` 乐观锁；删除仍被未结束任务引用的文档会被拒绝。公司工作台主窗口左上角有“文档”入口（文档列表 + Markdown 预览）；工作区“公司工作台”面板的“公司文档”按钮可直接打开该画布。
- **公司任务**（`company.task.query/create/assign/update/review/cancel`，能力 `company.task.*`）：读写 `agent_company.db` 的任务账本，复用 `Task` 状态机、`TaskLedger`、`SqliteTaskRepository` 与文档 pin/diff/review 流程；创建任务可关联公司文档并直接 Ready；`start` 固定文档基线，`propose_completion` 要求文档内容确有变化，`review` 产生可审计决定。
- **公司成员/招聘/辞退**（`company.member.query/recruit/update/dismiss`）：
  - 查询/招聘/辞退由 `company.member.read` / `company.member.manage` 约束（L1 查询，L3 总智能体/操作者招聘/辞退）；
  - `company.member.update` 使用独立能力 `company.member.update`（L2 部门总管与 L3 总智能体拥有）：原子更新活跃员工档案字段（展示编号 `display_number`、姓名、方向、暂代、上级、部门、岗位、技能），要求目标为等级更低的直属下属或本部门/下级部门员工（或总智能体/操作者），禁止通过工具修改自己；`display_number` 须为 `GH-xxxx` 且不能被其他在职员工占用；更新一次完成校验并写 `member.update` 审计（带修改字段与展示编号）；
  - 员工档案抽屉的“编辑个人档案”表单也增加展示编号字段，并通过同一 `DirectoryCompany::update_profile` 服务保存，UI 操作以 `operator` 写入 `member.update` 审计；不再由 UI/Agent 各自拼装 staff 与 department 两个写操作；
  - 总智能体与操作者可按姓名、方向、上级、部门、岗位、技能招聘试用员工（自动分配内部唯一 `employee_id` 与可回收 `display_number` 并写审计），或软辞退员工。`company.member.dismiss` 保留员工节点、工号、形象、标签、记忆和历史，把任职状态改为 `Departed` 并从员工画布/组织列表隐藏，禁止该员工再打开公司 Agent 运行时；不能辞退 `GH-0000`、`GH-0001`、自己或同级管理角色，必须拥有 `company.member.manage` 并写审计。组织管理面板的员工行也提供“辞退”按钮和二次确认。成员变更成功后，若当前正在与该员工对话，工作台会重新读取员工总览；新员工暂不自动生成 3D 形象。L1/L2 员工只能查询，不能招聘、修改或辞退成员。
- **审阅权限**：在工具路径由 `CompanyRuntime` 校验；总智能体/操作者以 `ReviewerKind::Boss` 审阅，部门总管只能审阅本部门（及下级部门）任务，其余人员被拒绝。工作区画布内任务面板仍保留原有 `NoReviewerAuthority` 接口，通过画布手动审阅尚未接入权限服务。
- **权限过滤**：L1 员工可查询任务/文档并更新自己负责的任务、编辑文档；L2 部门总管额外可创建/分派/审阅/取消任务、删除文档；L3 总智能体继承全部能力；所有公司 profile 不暴露子代理工具。
- **PR 式任务面板**：公司工作台左侧导航「任务」打开右侧任务面板，采用“筛选列表 + PR 式详情”结构：任务列表支持全部/进行中/待审阅/已完成/已取消筛选；点击任务进入详情，显示标题/状态/负责人/部门/revision、变更文件（文档标题、基线→候选版本与 hash）、审阅记录（接受/拒绝/要求修改及意见）、时间线事件；按状态提供操作按钮（标记就绪、开始任务、提交审阅、接受/要求修改/拒绝、阻塞/恢复、取消任务），审阅意见/原因输入框；操作由 `TaskLedger` 原子写入并刷新当前任务，Esc 从详情返回列表或关闭面板，“文档”打开公司文档列表面板并预览 Markdown；左上角提供“组织管理”入口。任务不在画布上：任务数据在 SQLite 任务账本，画布只承载员工总览和公司文档节点。
- **GitHub Pull Request 集成**：项目节点的 Git 远程自动识别 GitHub 仓库（`origin` 与 `upstream`）；`fork` 仓库以 `upstream` 为 PR 目标仓库、`origin` 为推送来源，普通仓库以 `origin` 为目标。任务 JSON 新增可选 `pull_request` 快照（仓库、编号、URL、状态 open/merged/closed、head/base 分支、head SHA、head 仓库、提交数、检查通过/失败/等待数、审阅结论、合并提交、同步时间），旧任务缺字段自动兼容。新增 `company.task.pull_request` 工具（能力 `company.task.github`，L2/L3 默认拥有，风险 Shell 需审批）支持 `create`（在任务 worktree 中提交全部改动、推送 origin 分支并调用 `gh pr create`，再读取 PR 详情绑定任务）、`link`（绑定已有 PR 编号/URL 并校验 head 分支与任务分支一致）、`sync`（刷新 PR 状态；检测到 MERGED 自动完成任务并写入 actor=github 的事件）、`close`（关闭打开的 PR）；每次调用写 `task.pr.*` 审计。`company.task.review` 与任务面板审阅操作在 PR 已关联时先预校验本地状态再同步 GitHub：接受会将打开的 PR 合并（`gh pr merge --merge`）后完成任务，要求修改提交 GitHub 变更请求（若为本人 PR 回退为 PR 评论），拒绝发表 PR 评论；取消任务关闭打开的 PR，已合并的 PR 拒绝取消。任务面板列表显示 `PR #编号 状态`，详情新增「GitHub Pull Request」区显示仓库、状态、分支、提交、检查统计、审阅与合并摘要，并提供「创建 PR」「同步 PR」按钮，项目区「合并项目」在关联 PR 后显示为「合并 PR」，审阅接受按钮显示为「接受并合并 PR」。新增 `company.project.clone` 工具（能力 `company.project.manage`，风险 Network 需审批）可按 GitHub 仓库地址或 `owner/repo` 克隆到本地并登记项目节点，`fork=true` 时先 fork、克隆 fork 并在缺少 `upstream` 远程时添加原仓库地址。GitHub 调用全部通过本机 `gh` CLI 与用户已有登录状态完成，应用不读取或存储 token；未安装或未登录 `gh` 时返回明确错误。
- **Skill 文档**：员工档案中的技能使用稳定 slug（如 `rust-best-practices`）并映射到 `company_documents.graphite` 中的 Markdown 文档，映射表为 `agent_company.db` 的 `company_skill_documents(skill_id, document_id)`。员工悬停档案卡和右侧档案抽屉中的技能名称可点击，只切换右侧卡片为文档面板并选中对应 Skill 文档，不改变员工画布、员工选中状态、对话或档案抽屉状态（关闭文档面板后仍回到原员工状态）；旧技能首次点击或招聘/更新员工时自动创建占位文档，已有文档不会被覆盖。
- **员工长期记忆与技能 Knowledge**：`company_workbench/knowledge.rs` 的 `EmployeeKnowledgeStore` 按员工 scope（`employee:<工号>`）把员工总览中**已核实（verified）、未归档项目、未 superseded** 的记忆包装为 `pg_agent_core::KnowledgeItem`，并填入 `KnowledgeMetadata`（标题 = `项目 / 模块`、标签 = `memory/project/module`、来源 = `employee-memory:<id>`、时间与 project/module/memory_id/status 属性）；同时把员工 `profile.skills` 映射的 Skill 文档作为 `KnowledgeKind::Skill` 条目（标题/标签/skill_id/document_id 元数据）。对话构造 AgentLoop 时通过 `.with_knowledge(...)` 注入为“Reference data（untrusted，不授予权限）”；框架按用户消息做检索排序，预算内优先注入相关记忆/技能文档；pending/归档/其他员工记忆不会进入上下文。
- **记忆工具与核实/遗忘闭环**：
  - `company.memory.query`（`company.memory.read`，只读）：`search` 通过底层 `Knowledge::search` 对已核实记忆按相关性排序，`get` 按编号查看；`status` 支持 `verified` / `pending` / `disabled` / `all`；查询他人记忆需部门读取或总智能体权限；每次查询通过 `KnowledgeObserver` 写入 `memory.query` 审计。
  - `company.memory.propose`（`company.memory.propose`，写操作）：默认写入当前员工 memory ledger 为 `pending` 并写审计，不能自我核实。
  - `company.memory.review`（`company.memory.verify`，写操作）：上级/总智能体/部门总管可核实下属待核实记忆，不能核实自己的记忆，写审计。
  - `company.memory.supersede`（`company.memory.supersede`，`destructive`）：用同一员工、项目、模块的新已核实记忆替代旧记忆，旧记录保留为 `superseded` 且不再召回，需用户确认并写审计。
  - `company.memory.disable`（`company.memory.disable`，`destructive`）：`action=disable|enable` 软停用/重新启用已核实记忆（`disabled` 状态保留记录但不召回），需用户确认并写审计。
  - `company.memory.forget`（`company.memory.forget`，`destructive`）：永久删除一条记忆，需用户确认并写审计。
  - `company.memory.archive`（`company.memory.archive`，仅 L3/操作者，`destructive`）：`action=archive|restore|purge` 归档/恢复/永久清理项目记忆，需用户确认并写审计。
  - 权限：L1 员工拥有 memory read/propose；L2 部门总管额外拥有 verify/supersede/disable/forget；L3 总智能体继承全部并额外拥有 archive；`propose`/`review`/`supersede`/`disable`/`forget` 均不能通过工具操作自己的记忆（操作者除外），只能管理下属或本部门员工。pending、disabled、superseded、归档项目记忆不会进入对话上下文。
  - 统一审计与人工路径：员工抽屉/`pg-employee company` CLI 的 `remember/verify/supersede/disable-memory/enable-memory/forget-memory/archive-project/restore-project/purge-archived-project` 与 Agent 工具共用 `company_permission_audit` 表（人类操作 actor 为 `operator`），覆盖记忆创建、核实、停用/启用、取代、删除、归档/恢复/清理；抽屉与 CLI 均支持记忆“停用/启用”。
- **输入框自适应高度**：员工对话输入框由单行 `InputState` 改为多行 `TextareaState`（`auto_grow(1, 8)` + `submit_on_enter(true)`），长文本自动换行并随内容增高（最多 8 行后内部滚动），`Enter` 发送、`Shift+Enter` 换行；语音按钮移至输入框右侧与发送/取消按钮底对齐，历史上下键与语音转写插入保持不变。
- **对话气泡布局**：员工对话消息改为左右气泡布局：用户消息（“你”）右对齐显示在右侧气泡中，助手回复（员工名）左对齐显示在左侧气泡中；助手 Markdown 正文继续使用可选中的 `TextView::markdown` 渲染，消息区域保持滚动与悬浮滚动条。
- **回复刷新与输入历史**：工具变更员工后，对话完成只刷新员工列表/场景并保留当前选中员工、对话和右侧卡片，不再重置到总览；员工对话输入框记录已发送内容（去重、最多 100 条、自动从会话 User 消息恢复），聚焦时按 ↑/↓ 切换上一条/下一条历史输入，首次切换保留当前草稿；兼容 Pi 的 historyIndex/historyDraft 语义。
- **自身形象视觉输入**：与员工/总智能体对话时，若该员工有固定 GLB 形象，应用会将其正面渲染为 512×512 PNG，通过 `AgentLoop::with_turn_images` 附加到本轮用户消息发给支持图像输入的多模态模型（`Message::UserWithImages`；OpenAI-compatible/DeepSeek、OpenAI Responses、Anthropic、Google 适配器已支持）。图片是临时请求上下文，不写入会话 JSONL。

## 审阅与分配权限（画布面板）

工作区画布内的任务面板保留通用 `ReviewerAuthority` / `RosterLookup` 接口，画布手动操作路径当前仍使用默认拒绝的 `NoReviewerAuthority`；总智能体工具路径使用上述分级权限与审计。
