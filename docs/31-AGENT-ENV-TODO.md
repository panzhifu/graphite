# [DOC-087] Agent 通用环境与失败引导 TODO

> 状态：[已完成]
> 目标：不把业务动作固定成专用工具，而是让通用 shell 在正确环境里可用、失败事实清晰、流程知识按需加载（参考 DeepSeek Harness 的 sandbox/shell-env/guard 与 pi 的通用工具做法）。
> 相关：[DOC-041 Agent 核心](09-AGENT_CORE.md)、[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-079 工具运行时](25-TOOL_RUNTIME_TODO.md)、[DOC-086 Token 上下文优化](30-TOKEN-OPTIMIZATION-TODO.md)

## 背景

GH-0000（King）执行「在 GitHub 创建仓库并提交推送到远端」时，在没有专用工具的情况下反复在沙箱 shell 中换参数重试：

- 应用由 Explorer 启动时没有 `HTTP(S)_PROXY`，直连 `github.com:443` 超时，而 `api.github.com` 可直连，`gh` 可用、`git push` 失败；
- Windows 受限令牌沙箱下，Git for Windows 的 Schannel 返回 `SEC_E_NO_CREDENTIALS`，MSYS `sh.exe` 因 `CreateFileMapping ... Win32 error 5` 无法作为凭据助手运行；
- 现有 `repeat_guard` 只识别“同工具同参数”的重复，换参数绕过检测；模型把 token 拼进临时脚本/URL 绕路。

## 阶段 1：环境修复

- [x] 应用启动时继承 Windows 系统代理（WinINET 注册表 → `HTTP_PROXY`/`HTTPS_PROXY`/`NO_PROXY`），不覆盖已有代理变量，沙箱与普通子进程自动继承（`pg_shell::inherit_system_proxy`）
- [x] 评估在 Windows 上为沙箱 shell 提供 PowerShell/pwsh 执行器（避免 MSYS `sh` 受限问题），或在文档中明确沙箱内 `git push` 的边界

## 阶段 2：失败分类与提示（结构化结果事实）

- [x] `pg-shell` 新增失败诊断分类：沙箱 TLS（Schannel `SEC_E_NO_CREDENTIALS`）、沙箱子进程（MSYS/Cygwin `CreateFileMapping`）、网络不可达/超时、沙箱写拒绝、策略拒绝
- [x] `developer.shell` 结果 JSON 增加 `diagnosis`（kind + hint），超时/错误的输出也附带诊断提示；`developer.job.output` 同步
- [x] 诊断提示明确“这是环境/沙箱限制，不是命令写错；不要换参数反复重试，停下说明原因”

## 阶段 3：失败感知的循环卫生

- [x] `pg-agent-core` 在坚持相同调用提醒之外新增连续失败提醒：连续 3/5/8 次工具调用失败（即使参数不同）注入系统提醒，要求先分析原因或停下汇报
- [x] 补充单元测试覆盖阈值、成功后重置与新用户消息由新 run 重置

## 阶段 4：提示词与流程知识

- [x] 员工工作原则补充：不要把令牌写进命令、URL 或临时脚本；环境/网络/沙箱失败重试不超过 1 次并停下说明原因
- [x] 项目工具说明补充：GitHub 仓库创建/推送走通用 `gh`/`git`，沙箱内受限时用 `gh api` 或直接汇报，禁止写凭据脚本
- [x] 增加 GitHub 发布 runbook 文档，可挂为公司技能/知识按需加载（不新增写死的专用工具）

## 验证

- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `cargo test --locked --package pg-shell --package pg-agent-core --package graphite-company`
- [x] 重新构建并覆盖安装 `GraphiteCompany` 的 `graphite-company.exe` / `pg-employee.exe`

## 记录

- 2026-12-29：阶段 1 代理继承已完成；阶段 2（`pg_shell::diagnose_failure` + shell/job 结果 `diagnosis`）、阶段 3（`ConsecutiveFailureGuard`，连续 3/5/8 次失败提醒，识别工具输出中的 `diagnosis` 字段；子 Agent 历史不注入 System 事件）、阶段 4（提示词规则与 `docs/runbooks/github-publish.md`）已完成并通过 fmt/行数/clippy/三包测试。
- 2026-12-29：完成阶段 1 剩余项评估：在 Windows 受限令牌沙箱内实测 Windows PowerShell 5.1 可执行 `Write-Output`、`git --version` 与工作区写入（`read-only` 模式可启动），MSYS `bash` 仍因 `CreateFileMapping ... Win32 error 5` 失败；PowerShell 不解除令牌级 TLS/凭据限制且切换解释器会改变命令方言，因此保留 `cmd.exe`，沙箱内 `git push` 的边界与退路已写入 `docs/17-COMPANY-PILOT.md` 与 `docs/runbooks/github-publish.md`。已重新构建 release 并覆盖安装 `C:/Users/user/AppData/Local/Programs/GraphiteCompany/graphite-company.exe`（sha256 `ab8a5081...`）与 `pg-employee.exe`（sha256 `36a757a2...`），与 `target/release` 一致。
- 2026-12-29：按 DeepSeek Harness 方案改造 Windows 沙箱：受限 shell 改用原生 PowerShell（`pwsh` → Windows PowerShell → `cmd.exe`）；令牌移除 `LUA_TOKEN` 与 restricted `Users`，加入 Low 完整性与可继承 Low 无写上升标签、Everyone `FILE_DELETE_CHILD` 拒绝 ACE（Modify-only 目录先补所有者完全控制）；沙箱环境注入 `http.sslBackend=openssl`、原生 OpenSSH `GIT_SSH`（未自定义时）及用户已有 SSH 配置时的 `url.git@github.com:.insteadOf=https://github.com/`。实测沙箱内 `git ls-remote origin`、`git push --dry-run` 与 `git status` 通过，`C:\Windows\Temp` 写入被拒、私有临时目录可写。验证：fmt、行数（758 文件）、workspace clippy、`pg-shell` 42 项、`graphite-company` 433 项（3 ignored）、`pg-agent-core` 全部通过；重新构建并覆盖安装 `graphite-company.exe`（sha256 `25699fc1...`）。
