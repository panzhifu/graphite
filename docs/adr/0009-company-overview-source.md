# [DOC-076] 公司数据只来自员工总览

> 决策已采纳，功能已实现。

公司工作台不再读取外部 `organization/team.toml`、`pilot-seed.toml`、`organization/reviews/` 或 `organization/avatars/`，也不提供旧版 v2 试用库迁移。唯一数据源是配置目录下的总览工程：

```text
<配置目录>/agent-company/
├── agent_company.db
└── overview/canvases/overview.graphite
```

全新配置目录首次打开时创建空组织（顶层“公司”，无部门、岗位、员工）。员工、部门、岗位、标签、记忆和评审均通过总览画布读写；形象 GLB 作为文档素材资产保存，员工节点只保存 `AssetRef`。

公司应用不再区分普通模式与试用模式：窗口统一为公司工作台，移除 `--company-pilot` 与 `Graphite-Pilot.exe` 识别。审阅和分配权限暂不实现，宿主使用默认拒绝的 `NoReviewerAuthority`，待专门权限功能设计后再接入。

`pg-employee` 的形象工具 `create` 改为写入配置目录中的总览员工素材，不再写 Home 目录；`preview` 和 `render` 保持不变。

## 备选方案

- 继续读取外部名册并做迁移：需要维护名册解析、Home 校验和旧版导入，且与总览唯一事实来源冲突，已删除。
- 将审阅权限临时映射到总览岗位：会固化未经设计的权限模型，留待独立的审阅分配权限功能。
