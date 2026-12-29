# GitHub 发布 Runbook（创建仓库 + 提交 + 推送）

> 可挂为公司技能文档（skill_id 示例：`github-publish`），由员工通过 `company.skill.load` 按需加载；不是专用工具。

## 前置检查

1. 确认本机 `gh` 已登录：`gh auth status`。未登录时停下，请用户执行 `gh auth login`，不要询问或索取令牌。
2. 确认本地仓库状态：`git status --short`、`git log --oneline -3`、`git remote -v`。
3. 确认目标仓库是否存在：`gh repo view <owner>/<repo>`（已存在时不要重复创建）。

## 建仓与推送

1. 在项目目录提交本地改动：
   - `git add -A`
   - `git commit -m "<简洁说明>"`（没有改动可跳过）
2. 创建远端仓库并添加远端（二选一）：
   - 已有本地仓库：`gh repo create <owner>/<repo> --private --source . --remote origin --push`
   - 或分步：`gh repo create <owner>/<repo> --private` → `git remote add origin <url>` → `git push -u origin <branch>`
3. 确认远端：`git ls-remote origin` 或 `gh repo view <owner>/<repo>`。

## 沙箱内受限时的正确退路

- `git push` 若报 `SEC_E_NO_CREDENTIALS`（Sandbox Schannel）或 MSYS `CreateFileMapping ... Win32 error 5`（`sh.exe` 无法作为凭据助手）：
  - 这是 Windows 受限令牌沙箱限制，不是命令写错。
  - 不要改 `credential.helper`、`http.sslBackend`、不要写 `push.ps1` 之类临时脚本，也不要反复重试。
  - 可改用 `gh api`（Contents API）把本地提交的文件上传到远端分支；或直接向用户说明限制并请其授权在沙箱外执行 `git push`。
- 网络连接超时（`Failed to connect` / `Could not connect`）：
  - 重试最多 1 次；仍失败就停下说明是网络/代理问题，不要更换凭据或仓库地址硬试。

## 禁止

- 在命令行、Remote URL、临时脚本或文件中写入 token / 密码 / 私钥。
- 未经用户要求 force push、改历史、删除远端分支或创建公开仓库。
- 反复用不同参数重试同一个失败操作。

## 完成后汇报

- 仓库地址、分支、提交哈希、推送结果；失败时说明具体错误类别（沙箱 / 网络 / 权限）和下一步需要用户做的事。
