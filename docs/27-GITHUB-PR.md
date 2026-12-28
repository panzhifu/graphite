# [DOC-083] GitHub Pull Request 集成

> 当前实现：公司任务账本与 GitHub Pull Request 生命周期对齐，并通过 `gh` CLI 支持为第三方 GitHub 项目创建 fork 与项目节点。相关代码：`crates/pg-github`、`crates/pg-worktree`、`apps/graphite-company/src/company_workbench/{task_project,github_flow,project_github,task_pr_tool}.rs`、`apps/graphite-company/src/employee/task_panel/`。

## 设计边界

- `pg-github` 只负责仓库标识、PR 快照解析与 `gh` 子进程调用，不读写公司数据、不保存 token；认证复用本机 `gh auth login`。
- `pg-worktree` 负责 Git 仓库远程读取（读取原始 `remote.<name>.url`，不受 `insteadOf` 改写影响）、推送任务分支、确保远程存在与提交数统计。
- 公司任务账本持有 `TaskPullRequest` 快照；`Task` 仍是本地状态机的事实来源。PR 合并、审阅与取消通过 `github_flow` 在 GitHub 操作后更新任务，操作先预校验本地审阅再执行远端写入。
- UI 与 Agent 共用 `task_project` / `github_flow` / `project_github` 服务，不各自拼装 git/gh 命令。

## 数据形状

任务 JSON 可选字段 `pull_request`（缺省不序列化，旧任务自动兼容）：

```rust
pub struct TaskPullRequest {
    pub repository: String,      // PR 目标仓库 owner/repo（fork 时为 upstream）
    pub number: u64,
    pub url: String,
    pub title: String,
    pub state: TaskPullRequestState, // open / merged / closed
    pub draft: bool,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub head_repository: Option<String>,
    pub merge_commit: Option<String>,
    pub merged_at: Option<String>,
    pub mergeable: Option<String>,
    pub review_decision: Option<String>,
    pub checks_total: u32,
    pub checks_passing: u32,
    pub checks_failing: u32,
    pub checks_pending: u32,
    pub commit_count: u32,
    pub synced_at: i64,
}
```

## 目标仓库解析

- `origin` 必须是 GitHub 仓库（支持 `owner/repo`、HTTPS/SSH/`git@github.com:` URL）。
- 存在 `upstream` 且与 `origin` 不同：`base = upstream`（PR 目标），`head = origin`（推送来源，`--head <owner>:<branch>`）。
- 否则：`base = origin`，`head = origin`。
- 任务分支固定为 `company/task-<任务 UUID 前 8 位>`；link 时校验 PR `headRefName` 与任务分支一致，避免绑定无关 PR。

## 工具与权限

| 工具 | 能力 / 风险 | 行为 |
| --- | --- | --- |
| `company.task.pull_request` action=`create` | `company.task.github` / Shell | 在任务 worktree 提交全部改动，要求至少一个领先提交，推送 `origin`，调用 `gh pr create`，读取详情并绑定任务；已绑定 PR 或任务结束时拒绝 |
| `company.task.pull_request` action=`link` | 同上 | 绑定已有 PR 编号/URL，校验 head 分支，读取详情写入任务 |
| `company.task.pull_request` action=`sync` | 同上 | 刷新 PR 快照；`MERGED` 时将在进行中/待审阅任务自动完成并写入 `actor=github` 的 `GitHub PR #n merged` 事件 |
| `company.task.pull_request` action=`close` | 同上 | 关闭打开的 PR 并同步为 closed；已合并 PR 拒绝关闭 |
| `company.project.clone` | `company.project.manage` / Network | 克隆 GitHub 仓库到空/不存在目录并登记项目节点；`fork=true` 先 fork，克隆 fork，确保 `upstream` 指向原仓库；拒绝非空目录 |

- `company.task.github` 默认授予 L2 部门总管与 L3 总智能体，L1 员工默认不可见。
- 每次 `company.task.pull_request` 调用写 `task.pr.create/link/sync/close` 审计；`company.project.clone` 写 `project.clone` 审计。
- 工具风险为 Shell/Network，在 Trust 对话中走人工审批；后台消息 worker 无审批面时自动拒绝。

## 审阅与取消对齐

- `company.task.review` 与任务面板审阅共用 `review_task_with`：先对任务副本预校验本地审阅规则，再执行 GitHub 操作，最后持久化本地审阅并写回 PR 快照。
- 接受（Accepted）：PR 打开时先 `gh pr merge --merge`，要求最终状态为 merged，再完成任务；PR 已合并可直接接受；已关闭未合并拒绝。
- 要求修改（ChangesRequested）：调用 `gh pr review --request-changes`；若因是本人 PR 被 GitHub 拒绝（错误包含 `own pull request`），回退为 `gh pr comment` 内容 `请求修改：...`。
- 拒绝（Rejected）：发表 PR 评论 `Rejected by task review: ...`。
- 取消任务：打开状态的 PR 先关闭并同步状态再取消任务；已合并 PR 拒绝取消。
- 项目任务（无文档，仅关联项目）允许空候选文档哈希的审阅，`apply_review` 不再要求 reviewed hashes。

## 界面

- 任务列表副标题追加 `PR #编号 状态`。
- 任务详情新增「GitHub Pull Request」区块：已关联时显示 `owner/repo#编号`、状态徽标、标题、URL、head→base、提交数、检查通过/失败/等待、草稿、审阅结论、合并提交、head SHA 与「同步 PR」按钮；未关联时显示项目检测到的 GitHub 目标仓库（fork 显示「目标仓库 upstream · 来源 fork（fork）」），有 GitHub 远程且任务未结束/未提出时显示「创建 PR」。
- 项目区合并按钮在关联 PR 后显示「合并 PR」，点击调用接受流程合并 GitHub PR；审阅接受按钮显示「接受并合并 PR」。

## 验证

- `pg-github` 单测：仓库 URL/`owner/repo` 解析、PR 引用解析、`gh pr view` JSON 解析（checks/fork/merge commit）、`gh pr create` URL 解析、各命令参数构建、fork 响应解析。
- `pg-worktree` 单测：本地裸仓库验证 `remotes()`/`ensure_remote`/`push_branch`/`commits_ahead`。
- `graphite-company` 单测：本地 git 仓库 + 假 `GitHubOps` 覆盖创建 PR（提交/推送/绑定、fork 目标 upstream）、link 分支校验、sync 合并自动完成任务、接受合并 PR、本人 PR 回退评论、取消关闭 PR、项目 clone/fork 与 upstream 远程；任务模型覆盖 PR 字段序列化兼容、合并自动完成、仅项目任务审阅。
