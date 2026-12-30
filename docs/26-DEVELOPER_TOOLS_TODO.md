# [DOC-082] 原生编程工具与 Shell 工具 TODO

> 状态：[已实现]
> 更新日期：2026-12-30
> 相关文档：[DOC-041 Agent 核心](09-AGENT_CORE.md)、[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-077 开发者后端适配层](adr/0010-developer-backend.md)、[DOC-079 工具注册统一与公司权限 TODO](25-TOOL_RUNTIME_TODO.md)、[DOC-081 公司三层组织分级权限](adr/0012-company-permission-hierarchy.md)、[DOC-051 Agent 开发规范](11-AI_WORKFLOW.md)

## 1. 背景与目标

Graphite 当前只有文件型 `developer.*` 工具（`developer.file.list/read/edit/write`、`developer.code.search`、`developer.workspace.diff`，见 `apps/graphite-company/src/company_workbench/code_tool.rs`）、worktree 工具 `developer.worktree`，以及已废弃的外部编码后端 `developer.pi`（现已移除）。当时没有命令执行能力，模型无法自己运行构建、测试、格式化和 Git 命令。

目标：在统一工具运行时与公司权限体系内补齐原生编程能力，第一步落地 `developer.shell`，作为后续 shell 增强、读前观察、搜索与补丁能力的地基。

## 2. 借鉴来源（已确认）

参考对比结论：

- **dsh（deepseek-harness）**：工具契约、安全语义、输出与后台语义
  - `packages/shell/tool-bash`：`command`、`description`、`timeoutMs`、`workdir`、`run_in_background`、`sandbox_permissions` + `justification`；每次调用新 shell；「用 `workdir` 代替 `cd`」；输出保留尾部并把完整输出写入临时文件返回路径；被策略拒绝不换方式重试。
  - `packages/shell/bash-local` / `pwsh-local` / `bash-sandbox`：执行器与工具解耦，跨平台方言。
  - `packages/sandbox/sandbox-policy`：三档 `read-only` / `workspace-write` / `danger-full-access`，按会话记录为日志事件，文件与 shell 共用；一次性升权 fail-closed。
  - `docs/tool-execution-pipeline`：pre-execute、单调守卫、审批、around、post-execute、result 观察者（Graphite `pg-tool-runtime` 已对齐）。
- **Pi（pi-coding-agent）**：shell IO 的具体工程实现
  - `core/tools/bash.ts`、`output-accumulator.ts`、`truncate.ts`、`utils/shell.ts`、`utils/child-process.ts`。
  - 跨平台 shell 探测、进程树终止、有界尾部截断（2000 行 / 50KB）、完整输出临时文件、命令超时、结构化输出 `{ output, truncated, full_output_path, exit_code, wall_time_seconds }`。
  - 不借鉴其安全模型：Pi 没有逐工具审批与沙箱，Graphite 必须保留 `PermissionMode::Trust` 对 `ToolRisk::Shell` 的审批路径。
- **Codex（codex-rs）**：后续借命令策略与原生安全实现
  - `codex-rs/execpolicy`：命令解析 + 前缀规则 allow/deny/require-approval。
  - `codex-rs/shell-command`：shell 探测与命令解析。
  - 沙箱后端（Landlock / Seatbelt / Windows 受限令牌）与 `apply_patch` 语义。
  - `unified_exec` 的 PTY 持久会话复杂且与同步管线不匹配，暂不引入。
- **opencode**：仅在需要 shell 守护进程 / 持久 PTY / 跨重启接管时参考，暂不引入。

## 3. 已确认的设计决策

- **数据形状**：新增无 UI、无文档依赖的 `crates/pg-shell`，提供 `ShellRequest`、`ShellOutput`、`ShellError` 与本地执行器 `LocalShell`；同步 API，适配 `pg-tool-runtime::Tool::execute`。
- **执行契约**：每次调用启动全新 shell 进程；POSIX 使用 `bash -c`（回退 `sh -c`），Windows 优先 Git Bash（`bash.exe -c`），否则 PowerShell（`pwsh.exe` / `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command`），最后 `cmd /C`。超时/取消终止整个进程树。
- **输出**：合并 stdout/stderr；内存只保留尾部，默认上限 2000 行 / 50KB（双上限先到先截断）；超过上限时把完整输出写入临时文件，返回 `full_output_path` 并保留到调用结束（不自动删除，供后续读取）；未截断时不保留临时文件。
- **工作区约束**：`developer.shell` 的 `workspace` 必须是已注册的 active 项目根路径或该仓库的 linked worktree（复用 `code_tool` 的工作区解析）；`workdir` 为工作区内相对路径。shell 本身不做路径 jail；已登记 active 项目根目录和 linked worktree 都作为可开发项目目录；Git 项目可用 worktree 做分支隔离。
- **权限**：新增能力 `developer.shell`，默认仅 L3 总智能体拥有，可按能力覆盖授予；风险为 `ToolRisk::Shell`，`PermissionMode::Trust` 下自动进入 `ChatApproval` 人工确认；不加入 `auto_permitted` 自动放行列表。
- **审计**：每次执行写入 `company_permission_audit`（actor、`workspace:<path>`、`shell.exec`、能力 `developer.shell`、命令摘要 + 退出码 + 是否截断）。
- **不做兼容层**：直接注册进 `CompanyToolRegistry`；不引入后台 job、PTY、沙箱或命令自动放行，留待后续阶段。

## 4. 实施阶段清单

> 状态标记：`[ ]` 未开始；`[x]` 已完成。每阶段完成后按 `AGENTS.md` 运行定向测试、clippy、fmt、行数检查并记录结果。

### 阶段 1：`crates/pg-shell` 本地 shell 执行器

- [x] 新建 crate 并加入 workspace / `Cargo.lock`；不依赖 UI、公司数据与 `pg-agent-core`
- [x] `ShellRequest { command, cwd, timeout, max_lines, max_bytes }` 与默认值（2000 行 / 50KB）
- [x] `ShellOutput { exit_code, output, truncated, full_output_path, wall_time_secs }`
- [x] `ShellError { EmptyCommand, InvalidCwd, Spawn, Io, TimedOut, Cancelled }`，超时/取消携带已有输出
- [x] `LocalShell`：跨平台 shell 探测（POSIX bash/sh、Windows Git Bash → PowerShell → cmd）
- [x] 进程执行：合并 stdout/stderr、50ms 轮询取消与超时、进程树终止（Windows `taskkill /T /F`；Unix 进程组 `kill -KILL`）、退出码归一化（信号 = 128 + signal）
- [x] 输出累积器：有界内存尾部、双上限尾部截断、截断时完整输出落盘临时文件
- [x] 单测：成功输出、非零退出码、stdout+stderr 合并、行/字节截断与完整输出文件、超时、取消、无效 cwd/命令

### 阶段 2：公司应用 `developer.shell` 工具

- [x] `permissions.rs` 新增 `capabilities::DEVELOPER_SHELL = "developer.shell"`，L3 默认套餐包含
- [x] 新增 `company_workbench/shell_tool.rs`：`developer.shell`，参数 `workspace`、`command`、`workdir`?、`timeout_secs`?、`description`?
- [x] 复用 `code_tool` 工作区解析（注册的 active 项目根或 linked worktree）与 `workdir` 工作区内校验
- [x] 风险 `ToolRisk::Shell`，能力 `developer.shell`，结构化 JSON 输出并声明输出 schema
- [x] 写权限审计 `shell.exec`；取消映射为 `AgentError::Cancelled`，超时/失败带上尾部输出与完整输出路径
- [x] 注册进 `CompanyToolRegistry`；系统提示补充 shell 使用约束
- [x] 测试：L3 可发现/执行，L1/L2 默认不可发现；未注册工作区被拒绝；`workdir` 逃逸被拒绝；真实执行 echo；通过 registry 执行
- [x] 更新 `docs/17-COMPANY-PILOT.md`、`docs/25-TOOL_RUNTIME_TODO.md` 指向本文档

### 阶段 3：开发者工具增强（后续）

- [x] 读前观察与版本 CAS：借鉴 dsh `fs-observation-policy`，`code_tool` 的 `edit/write` 记录每会话观察版本，未读编辑 / 文件已变更分别返回稳定错误
- [x] 搜索升级：借鉴 dsh `tool-fs-search` / Pi `grep`，改用 ripgrep（或内置遍历 + 正则）并支持正则、上下文行、溢出文件
- [x] 多文件补丁：借鉴 Codex `apply_patch` / dsh preflight，新增 `developer.apply_patch`（预检 + 逐操作报告）
- [x] 结构化输出与展示：`company_workbench/developer_output.rs` 为全部 `developer.*` 工具定义类型化输出契约并声明真实输出 schema，运行时校验支持 `$ref`/`$defs`/`allOf`/`anyOf`/`oneOf`；聊天工具卡片按 typed 输出渲染 diff（新增/删除/hunk 着色）、补丁操作、命令结果（退出码/耗时/诊断/截断日志路径）、搜索命中与上下文、文件列表/读取、任务/终端表格与字段卡片，未知或失败输出回退纯文本

### 阶段 4：Shell 命令策略与后台任务

- [x] 命令策略：`crates/pg-shell/src/policy.rs`，命令分段 token 化 + 前缀 allow/deny 规则（内置只读安全命令允许、危险命令拒绝、动态替换/重定向/未知命令询问）；`ShellPolicy::default()` 与自定义规则；接入 `ChatApproval`（Allow 免审批、Deny 直接拒绝）与 `developer.shell` 工具（Deny 工具层再拒绝）
- [x] 后台任务：`crates/pg-shell/src/jobs.rs`，`developer.shell` 增加 `run_in_background` 返回 `{job_id,status}`；新增 `developer.job.output` / `developer.job.list` / `developer.job.kill`（同 `developer.shell` 能力）；按 `session_id` 隔离、进程树终止、运行中尾部快照、完成后完整日志落盘路径；上限 64 个任务并优先清理已完成任务
- [x] 测试：pg-shell 新增策略 4 项、后台任务 3 项测试；公司集成测试覆盖策略拒绝、后台执行、输出轮询、列表与跨会话隔离；`approval` 单元测试覆盖策略决策

### 阶段 5：沙箱模式与持久终端

- [x] 沙箱模式层：`pg_shell::SandboxMode`（`read-only` / `workspace-write` / `danger-full-access`），会话级模式存于公司应用 `code_tool/sandbox.rs`，默认读 `GRAPHITE_SANDBOX_MODE` 环境变量，否则 `workspace-write`；`read-only` 禁止 `developer.file.edit/write/apply_patch`，并拒绝 `developer.shell` / `developer.terminal.send` 中非策略放行的命令（`SANDBOX_DENIED`）；`workspace-write` 与 `danger-full-access` 保持现有写约束、命令策略与审批
- [x] 持久终端：`crates/pg-shell/src/terminal.rs`（bash/sh 长驻进程 + 每命令标记帧），环境变量与目录跨命令保持；新增 `developer.terminal.open` / `developer.terminal.send` / `developer.terminal.close` / `developer.terminal.list`（能力 `developer.shell`），按会话隔离，超时/取消/关闭终止进程树，输出 2000 行/50KB 尾部截断并落盘完整日志；`send` 受命令策略与沙箱模式约束，执行后清空该会话文件观察状态；PowerShell/cmd 暂不支持持久终端并返回明确错误
- [x] 测试：pg-shell 新增沙箱模式 1 项、持久终端 3 项测试；公司集成测试覆盖只读沙箱阻断文件/命令、持久终端状态保持、策略拒绝、会话隔离与关闭；`approval` 单元测试覆盖 `developer.terminal.send` 策略决策

### 阶段 6：OS 沙箱包装与模式持久化

- [x] OS 沙箱包装：`pg-shell/src/sandbox.rs` 按模式包装 shell 命令（`LocalShell::with_sandbox`）：Linux 检测并使用 `bwrap`（只读 `--ro-bind / /`，`workspace-write` 额外 `--bind <workspace>` + `--tmpfs /tmp`，`--die-with-parent`）；macOS 使用 `sandbox-exec` 生成写限制 profile（`read-only` 仅允许系统临时目录与 `/dev/null`，`workspace-write` 额外允许工作区）；无包装或 `danger-full-access` 透传；前台命令、后台任务与持久终端共用
- [x] 会话模式持久化与切换：`agent_company.db` 新增 `company_sandbox_modes(session_id, mode, updated_at)`；新增 `developer.sandbox.get`（返回当前模式、OS 后端名与默认模式）与 `developer.sandbox.set`（风险 `ToolRisk::Shell`，需用户审批，持久化并写 `sandbox.mode.set` 审计）；文件工具与 shell/terminal 统一读取持久化模式，未设置时回退 `GRAPHITE_SANDBOX_MODE` / `workspace-write`
- [x] 测试：pg-shell 新增 bwrap / sandbox-exec 参数与 profile 生成、透传 4 项测试；公司测试覆盖只读沙箱持久化、`developer.sandbox.get/set` 与审计

### 阶段 7：会话日志回放与只读网络约束

- [x] 可回放会话日志事件：`pg-agent-core` 新增 `SessionEvent::SandboxMode { mode }`（JSONL 可序列化，上下文压缩与 token 估算忽略该事件，不进入模型消息）；`CompanyPermissionContext.session_events` 事件接收槽在 `developer.sandbox.set` 时写入；公司对话线程在回合结束后把事件追加到会话并随 JSONL 保存，加载会话时从最近事件回放并同步到 `company_sandbox_modes`
- [x] 只读网络约束：`read-only` 模式下 bwrap 追加 `--unshare-net`，sandbox-exec profile 追加 `(deny network*)`；`workspace-write` 保持网络可用
- [x] 测试：`pg-agent-core` 新增 `sandbox_mode_event_round_trips`；公司测试覆盖 `developer.sandbox.set` 写入 session event 接收槽

### 阶段 8：界面开关与公司默认模式

- [x] 公司级默认沙箱模式：`company_sandbox_modes` 保留 `__default__` 行（`default_sandbox_mode` / `set_default_sandbox_mode`）；模式解析优先级为「会话覆盖 → 公司默认 → `GRAPHITE_SANDBOX_MODE` → `workspace-write`」
- [x] 人类操作者界面开关：公司工作台设置页新增「Shell 沙箱」分组与「Shell 沙箱默认模式」下拉（只读 / 工作区可写 / 完全访问），保存即写 `agent_company.db` 并以 `operator` 写入 `sandbox.mode.default` 审计
- [x] 测试：`company_default_sandbox_mode_applies_without_session_override` 覆盖默认模式回退与会话覆盖优先

### 阶段 9：PowerShell 持久终端

- [x] `LocalShell::spawn_persistent` 支持 PowerShell：以 `-NoLogo -NoProfile -NonInteractive -EncodedCommand <UTF-16LE base64 循环脚本>` 启动，每命令以 UTF-8 base64 载荷（标记前缀 + 换行 + 命令）经 stdin 发送；循环脚本用 dot-source 脚本块捕获 `2>&1` 输出与异常、保持变量/目录状态，回写标记与退出码；进程 stderr 置空避免 CLIXML 噪声
- [x] `pg-shell/src/terminal.rs` 按 shell 类型选择标记帧协议（bash/sh 用 `printf` 标记，PowerShell 用 base64 载荷 + 循环脚本标记）；cmd 仍返回明确不支持错误
- [x] 测试：`powershell_persistent_terminal_keeps_state`（变量跨命令保持、抛错退出码 1 与错误输出）在 Windows 上通过

### 阶段 10：Windows 原生沙箱后端（已实现）

- [x] 受限令牌 + capability SID + ACL + `WinSta0\Default` 交互桌面（`crates/pg-shell/src/windows_sandbox.rs`）：
  - **工作区 capability SID**：由规范化工作区路径哈希生成确定性 `S-1-5-21-…`；`workspace-write` 模式下用 Win32 ACL API 给工作区根目录授予 `Modify`（`(OI)(CI)` 继承，已有文件自动传播），并放入 restricting SIDs；`read-only` 不授予也不放入该 SID
  - **每会话 SID 与私有临时目录**：每次启动生成随机会话 SID，创建私有临时目录并授予该 SID 写权限（仅 `workspace-write`；`read-only` 不授予，仅保留可读环境），`TEMP/TMP/TMPDIR` 指向该目录；`read-only` 额外设置 `GIT_OPTIONAL_LOCKS=0`
  - **桌面**：早期使用 `CreateDesktopW` 私有桌面，但会令 `git.exe`/MSYS2 在受限令牌下 `STATUS_DLL_INIT_FAILED (0xC0000142)`；现改为 `STARTUPINFOW.lpDesktop = WinSta0\Default` 并 `SW_HIDE` 隐藏窗口，限制仍由受限令牌/capability SID/ACL/临时目录保障，进程结束后删除临时目录
  - **受限令牌**：`CreateRestrictedToken` flags `DISABLE_MAX_PRIVILEGE | WRITE_RESTRICTED`（无 `LUA_TOKEN`）；restricting SIDs = 登录 SID + Everyone（workspace-write 另加工作区 capability SID 与会话私有临时目录 SID，不含 `Users`）；开启 `SeChangeNotifyPrivilege`，令牌降为 Low 完整性，默认 DACL 授予 logon SID 完全控制；授权目录同时添加能力 SID 写/删除 ACE、Everyone `FILE_DELETE_CHILD` 拒绝 ACE 与 Low 无写上升强制标签（仅所有者 Modify 的目录先补所有者完全控制 ACE 以写入标签）
  - **启动**：`CreateProcessAsUserW` + `DETACHED_PROCESS | CREATE_UNICODE_ENVIRONMENT` + NUL/管道句柄 + 自建 UTF-16 环境块（`CREATE_NO_WINDOW` 在受限令牌下会导致 `STATUS_DLL_INIT_FAILED`，改用 `DETACHED_PROCESS`）；`CreateProcessAsUserW` 失败返回结构化错误并回滚临时目录
  - **Shell 选择**：Windows 受限沙箱下经 `LocalShell::for_sandbox` 选择原生 PowerShell（`pwsh.exe` → `powershell.exe` → `cmd.exe` 兜底，参考 DeepSeek Harness 默认）；`cmd` 持久终端仍支持 `/Q /V:ON` 标记帧。沙箱子进程环境注入 `http.sslBackend=openssl`、原生 OpenSSH `GIT_SSH`（未自定义时）及用户已配置 SSH 时的 `url.git@github.com:.insteadOf=https://github.com/`，使沙箱内 `git ls-remote`/`git push --dry-run` 可用
  - **已知边界**：读取仍不受限（与 dsh Windows 档一致报告 partial 语义）；NTFS 硬链接可别名同一文件；仅授予工作区 + 私有临时目录写权限，用户目录/其他盘位置写入被拒；Windows 下 `developer.sandbox.get` 报告 `backend: "windows-restricted-token"`
- [x] 测试：`windows_restricted_token_sandbox_enforces_writes`（已有文件传播写、新文件、工作区外写入拒绝、只读模式拒绝写且允许读）、`windows_confined_sandbox_uses_powershell`、`restricted_token_is_low_integrity`、`grant_directory_write_applies_allow_deny_and_low_label`、`git_env_defaults_*`、`cmd_persistent_terminal_keeps_state`；公司测试覆盖 `developer.shell`/`developer.terminal`/只读沙箱在 Windows 沙箱 shell（PowerShell）下的执行

## 5. 进度记录

- 2026-12-28：完成阶段 3（读前观察/版本 CAS、正则搜索、apply_patch）：拆分为 `code_tool/{workspace,observe,files,search,patch}.rs`；`observe` 按会话记录文件版本并强制 `FS_NOT_OBSERVED` / `FS_STALE_VERSION` / `FS_NOT_FOUND`，`developer.shell` 执行后清空会话观察；`developer.code.search` 改用 `pattern` 正则（`literal`/`ignore_case`/`context`）并在截断时落盘完整结果；新增 `developer.apply_patch`（Codex 风格 Add/Update/Delete/Move，只读预检 + 顺序提交 + 逐操作审计）；修复 `write` 新建文件时 `jailed_path` 新文件标志误用问题。`code_tool` 8 项测试通过（含多文件补丁、移动、预检拒绝、搜索溢出）。结构化输出 schema 与 UI diff 展示仍未做。
- 2026-12-28：阶段 3 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --package graphite-company --all-targets -- -D warnings` 通过；`cargo test --locked --package pg-shell` 12 项通过；`cargo test --locked --package graphite-company` 405 通过 / 0 失败 / 3 忽略（顺手修复两个既有 Windows 测试：`code_tool` 路径分隔符断言、`worktree_tool` 测试仓库 `core.autocrlf=false`）。阶段 4 未开始。
- 2026-12-28：完成阶段 4（命令策略 + 后台任务）：`pg-shell/policy.rs` 命令分段 token 化与前缀 allow/deny 规则；`ChatApproval` 对策略 Allow 免审批、Deny 直接拒绝，`developer.shell` 工具层对 Deny 返回 `SHELL_POLICY_DENIED`；`pg-shell/jobs.rs` 提供按会话隔离的后台任务、尾部快照、完整日志落盘与进程树终止；新增 `run_in_background` 与 `developer.job.output/list/kill` 工具；沙箱与持久终端移至阶段 5 后续。验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --package pg-shell --all-targets -- -D warnings`、`cargo clippy --locked --package graphite-company --all-targets -- -D warnings` 通过；`cargo test --locked --package pg-shell` 19 通过；`cargo test --locked --package graphite-company` 407 通过 / 0 失败 / 3 忽略。
- 2026-12-28：完成阶段 5（沙箱模式层 + 持久终端）：`pg_shell::SandboxMode` 与公司 `code_tool/sandbox.rs` 会话模式（`GRAPHITE_SANDBOX_MODE`，默认 `workspace-write`；`read-only` 禁止文件写入和所有非策略放行命令，工具层返回 `SANDBOX_DENIED`）；`pg-shell/terminal.rs` 实现 bash/sh 长驻持久终端，新增 `developer.terminal.open/send/close/list` 工具（按会话隔离、策略与沙箱门控、超时/取消/关闭杀进程树、输出截断与落盘、执行后清空文件观察）；公司测试拆出 `developer_tool_tests.rs` 以满足 800 行限制。OS 级沙箱后端（Landlock/Seatbelt/Windows 受限令牌）、沙箱模式切换 UI/日志事件与 PowerShell 持久终端移至阶段 6。验证：fmt、行数检查（717 文件）、pg-shell 与 graphite-company clippy 通过；`cargo test --locked --package pg-shell` 23 通过；`cargo test --locked --package graphite-company` 410 通过 / 0 失败 / 3 忽略。
- 2026-12-28：完成阶段 6（OS 沙箱包装 + 模式持久化）：`pg-shell::sandbox` 增加 bwrap（Linux）与 sandbox-exec（macOS）包装、`LocalShell::with_sandbox` 接入前台/后台/持久终端，Windows 回退 `policy-only`；`agent_company.db` 新增 `company_sandbox_modes` 表持久化会话模式；新增 `developer.sandbox.get` / `developer.sandbox.set`（set 风险 Shell 需审批并写 `sandbox.mode.set` 审计）；剩余 Windows 受限令牌/ACL 后端、模式切换 UI/Session 事件与 PowerShell 持久终端列入阶段 7。验证：fmt、行数检查（718 文件）、pg-shell 与 graphite-company clippy 通过；`cargo test --locked --package pg-shell` 26 通过；`cargo test --locked --package graphite-company` 411 通过 / 0 失败 / 3 忽略。
- 2026-12-28：完成阶段 8（设置页默认沙箱模式开关）：`company_sandbox_modes` 新增 `__default__` 默认行（`default_sandbox_mode` / `set_default_sandbox_mode`）；模式优先级会话覆盖 → 公司默认 → `GRAPHITE_SANDBOX_MODE` → `workspace-write`；公司设置页新增「Shell 沙箱」分组下拉（操作者保存默认模式并写 `sandbox.mode.default` 审计）。Windows 受限令牌/ACL 与 PowerShell 持久终端列入阶段 9 后续。验证：fmt、行数检查（718 文件）、pg-shell / pg-agent-core / graphite-company clippy 通过；pg-shell 26 通过；graphite-company 412 通过 / 0 失败 / 3 忽略。
- 2026-12-28：完成阶段 7（会话日志回放 + 只读网络约束）：`SessionEvent::SandboxMode` 进入 `pg-agent-core` 会话日志，`developer.sandbox.set` 通过 `CompanyPermissionContext.session_events` 写入并由公司对话线程持久化与回放；`read-only` 下 bwrap `--unshare-net`、sandbox-exec `(deny network*)`。Windows 受限令牌/ACL、沙箱模式 UI 开关与 PowerShell 持久终端列入阶段 8。
- 2026-12-28：阶段 7 验证：fmt、行数检查（718 文件）、pg-shell / pg-agent-core / graphite-company clippy 通过；`cargo test --locked --package pg-shell` 26 通过；`cargo test --locked --package pg-agent-core` 65+37+9+6+2 通过；`cargo test --locked --package graphite-company` 411 通过 / 0 失败 / 3 忽略。
- 2026-12-28：新增 `crates/pg-shell`（`ShellRequest` / `ShellOutput` / `ShellError` / `LocalShell`），实现跨平台 shell 探测、合并 stdout/stderr、尾部 2000 行 / 50KB 截断与完整日志临时文件、超时与取消终止进程树；12 项单测通过（Windows 上实际探测 Git Bash）。
- 2026-12-28：新增 `developer.shell` 工具（`company_workbench/shell_tool.rs`）与 `developer.shell` 能力（默认 L3），接入 `CompanyToolRegistry`、工作区校验与 `shell.exec` 审计；3 项公司集成测试通过：`developer_shell_is_l3_only_and_profile_scoped`、`developer_shell_runs_command_in_registered_project_and_audits`、`developer_shell_rejects_unregistered_workspace_and_escaping_workdir`。
- 2026-12-28：验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --package pg-shell --all-targets -- -D warnings`、`cargo clippy --locked --package graphite-company --all-targets -- -D warnings`、`cargo clippy --locked --package pg-developer --all-targets -- -D warnings` 均通过；`cargo test --locked --package pg-shell` 12 项通过；`cargo test --locked --package graphite-company` 398 通过 / 2 失败 / 3 忽略，两个失败为既有 Windows 环境问题（`code_tool` 路径分隔符断言、`worktree_tool` CRLF 断言），与本次改动无关。

- 2026-12-28：完成阶段 9（PowerShell 持久终端）：`pg-shell` 以 `powershell -EncodedCommand` 循环脚本 + base64 载荷实现持久 PowerShell，dot-source 脚本块保持状态并捕获错误，进程 stderr 置空避免 CLIXML；`terminal.rs` 按 shell 类型选择标记协议；新增 Windows 测试 `powershell_persistent_terminal_keeps_state`。Windows 受限令牌/ACL 后端移至阶段 10。验证：fmt、行数检查（718 文件）、pg-shell / graphite-company clippy 通过；`cargo test --locked --package pg-shell` 27 通过；`cargo test --locked --package graphite-company` 412 通过 / 0 失败 / 3 忽略。

- 2026-12-28：阶段 10 调研与评估：查阅 `codex-rs/windows-sandbox-rs`（约 3 万行）的受限令牌/capability SID/私有桌面/ACL/ConPTY 实现，并在 `pg-shell` 做了最小受限令牌启动实验；确认缺少私有桌面 ACL 与 capability SID ACL 时无法既启动进程又限制写入，实验代码已回退到 `policy-only`，保留阶段 10 待实现。验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、pg-shell / graphite-company clippy 与测试通过（pg-shell 27、graphite-company 412）。

- 2026-12-28：完成阶段 10（Windows 原生沙箱）：实现工作区 capability SID + ACL 继承授权、每次启动私有桌面 DACL、会话 SID 私有临时目录、`CreateRestrictedToken(WRITE_RESTRICTED)` + `CreateProcessAsUserW`，Windows 沙箱 shell 默认使用 `cmd.exe`，新增 cmd 持久终端标记帧；`developer.sandbox.get` 在 Windows 报告 `backend=windows-restricted-token`。验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（721 文件）、pg-shell / graphite-company clippy 通过；`cargo test --locked --package pg-shell` 28 通过（含 Windows 受限令牌沙箱与 cmd 持久终端）；`cargo test --locked --package graphite-company` 412 通过 / 0 失败 / 3 忽略。

- 2026-12-28：移除 `developer.pi` 工具与 `crates/pg-developer`（Pi 后端适配层），同步删除 `developer.pi` 能力、注册与测试断言，更新 `docs/adr/0010`（标记废弃）、`docs/17`、`docs/25`、`GLOSSARY` 与权限测试；`developer.*` 现全部为仓内原生工具。

- 2026-12-28：编程工具继续完善：搜索改用 `ignore` crate 遍历（尊重 `.gitignore`/`.ignore`/隐藏文件并跳过 `.git`/`target`/`node_modules` 等构建目录，结果排序稳定）；命令策略补充 cmd 安全只读命令 `findstr/more/tree/ver`；系统提示明确 Windows 受限沙箱 shell 为 cmd 语法。移除 Pi 后完整验证：fmt、行数检查、pg-shell / graphite-company clippy 与测试通过。

- 2026-12-29：Windows 沙箱对齐 DeepSeek Harness：受限 shell 改为原生 PowerShell（`pwsh` → `powershell.exe` → `cmd.exe` 兜底）；`winsec` 拆出 `winsec/acl.rs`，移除 `LUA_TOKEN`/restricted `Users`，加入 Low 完整性与目录 Low 标签 + `FILE_DELETE_CHILD` 拒绝 ACE，并为仅 Modify 的目录补所有者完全控制以写入标签；沙箱子进程环境注入 OpenSSL、原生 OpenSSH 与 GitHub HTTPS→SSH 重写（仅用户已配置 SSH 时）。实测沙箱内 `git ls-remote origin`、`push --dry-run` 正常，越界写 `C:\Windows\Temp` 被拒；`pg-shell` 42 项、`graphite-company` 433 项（3 ignored）、`pg-agent-core` 全部测试与 workspace clippy 通过。

- 2026-12-30：完成阶段 3 剩余的结构化输出与展示：新增 `company_workbench/developer_output.rs` 类型化输出契约（文件列表/读取/搜索/编辑/写入/diff/补丁、shell/后台任务/持久终端/沙箱/worktree），全部 `developer.*` 工具的 `output()` 改为真实 schemars schema，生产输出由同一批结构体序列化；`pg-tool-runtime` 输出校验补齐 `$ref`/`$defs`/`allOf`/`anyOf`/`oneOf`；聊天工具卡片新增 `employee/chat/tool_view.rs` 纯展示模型与结构化渲染，`developer.workspace.diff`、`developer.file.edit`、`developer.worktree` review/prepare 显示带 +/-/hunk 着色的 diff，`developer.apply_patch` 显示逐项操作，shell/job/terminal 显示退出码/耗时/诊断/截断日志路径与输出，搜索显示命中与上下文，文件列表/读取与任务/终端列表各用对应卡片；单测覆盖 schema 声明（18 个 developer 工具）与解析分支，`graphite-company` 全量 484 通过 / 4 ignored，`pg-tool-runtime` 24 通过，fmt、行数检查与 workspace clippy 通过；release 构建 `graphite-company` / `pg-employee` 并覆盖安装到本机 `AppData/Local/Programs/GraphiteCompany`（旧文件备份 `.20261230.bak`，`graphite-company` sha256 `897092bbf2aa41854a8b9c9a7087b578002bea31c59fb12736e2185a360b8808`，`pg-employee` sha256 `df78cad242ba3c82d6761dc7c559848ee21d300054acd3a136d6147215f32e13`）。

- 2026-12-30：修复输出与卡片细节：`developer.file.read` 输出内容改用真实制表符/换行（`1\tline1\n`），移除聊天卡片反转义；`developer.file.edit` 多处替换（含 `replace_all`）时在卡片注明仅展示单次替换差异；`developer.apply_patch` 卡片补充补丁正文 diff 着色；`developer_output` 输出契约移除 `deny_unknown_fields`，兼容旧会话和新增字段；补充对应单测。

## 6. 关键风险与注意

- 单文件不得超过 800 行；新模块按职责拆分。
- 不记录用户敏感环境变量；审计只记录命令摘要与结果元数据。
- 超时与取消必须终止整个进程树，避免 shells 遗留子进程。
- 审批必须由宿主确定性执行，shell 不得因提示词而绕过 `ToolRisk::Shell` 审批。
- Windows 与 Unix 的退出码、换行、shell 探测都要有可运行的测试；当前开发机为 Windows。

- 2026-12-30（第二轮修复与安装）：`graphite-company` 全 feature 组合构建恢复（模块门控、bootstrap/voice key 拆分、workflow 警告清理），`--no-default-features` / `+workflow` / `+agent` / `--features workflow` / `--all-features` 的 check 与 all-features clippy 通过；workspace 全量测试 1772 通过 / 0 失败 / 8 ignored（`graphite-company --all-targets --all-features` 498 通过 / 4 ignored）；release 重新构建并覆盖安装 `graphite-company` / `pg-employee`（备份 `.20261230-2.bak`，新 `graphite-company` sha256 `692d2d6c22b2b9a740739f2504e58515fdc37aee4d5668afe794c00f2f353a2e`）。
