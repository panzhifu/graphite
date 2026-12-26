# [DOC-062] 公司工作台与员工总览

> 公司工作台位于 `apps/graphite-company`，数据访问与命令行位于 `apps/graphite-company/pg-employee`。本文说明当前实现。

## 数据来源

公司工作台只读写配置目录下的总览工程，不读取外部名册或旧版 v2 库：

```text
<配置目录>/agent-company/
├── agent_company.db                  # 总览工程指针库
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

点击员工形象放大后，左侧显示与该员工的对话结果区域，员工形象下方显示消息输入框和语音输入按钮，右侧仍为该员工的档案抽屉。对话使用 `config.json` 中当前的 AI 服务商配置和系统凭据管理器中的 API Key；本地地址与 Ollama 不读取 API Key。不修改画布或员工数据。对话历史目前仅在本次运行内保留，切换员工后重新开始。模型输出的思考流（`reasoning_content` / `reasoning`）显示为“思考中…”，正式回复到达后替换为正文；后台线程异常退出、通道中断或请求失败都会结束“回复中”状态并显示错误，取消后可直接重新发送。

## 审阅与分配权限

公司工作台任务模块保留通用 `ReviewerAuthority` / `RosterLookup` 接口，但当前生产环境使用默认拒绝的 `NoReviewerAuthority`，不授予审阅或负责人分配权限。专门的审阅分配权限功能另行设计。
