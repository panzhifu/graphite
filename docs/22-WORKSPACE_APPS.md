# [DOC-074] 工作区结构：框架 crate 与独立应用

> 状态：[第一阶段]（框架工作区已建立 `apps/graphite-editor`，产品迁移在各自工作树推进）
> 目标：同一仓库、独立产品模块、共享基础框架；三个应用可独立编译，按需选择底层能力。

## 1. 最终结构

```text
graphite/
├── crates/                   # 通用基础框架
│   ├── pg-geometry/
│   ├── pg-model/
│   ├── pg-storage/
│   ├── pg-history/
│   ├── pg-interaction/
│   ├── pg-tool-api/
│   ├── pg-agent-core/
│   ├── pg-error/
│   ├── pg-log/
│   ├── pg-config/
│   └── ...
│
├── apps/                     # 独立应用
│   ├── graphite-editor/      # 通用画布编辑器
│   ├── graphite-mindmap/     # 思维导图
│   └── graphite-company/     # 公司管理系统
│
└── Cargo.toml
```

依赖方向：

```text
通用编辑器     思维导图     公司管理系统
    │             │             │
    └─────────────┼─────────────┘
                  ↓
           Graphite 基础框架
```

## 2. 边界规则

- `crates/` 只放通用框架能力，不出现具体产品业务规则、产品 UI 组合或产品专用数据结构。
- `apps/` 放各产品入口、产品 UI、产品专用交互、Agent 工具注册和业务模型。
- 应用可以依赖任意 `crates/` 框架 crate；框架 crate 不得反向依赖应用。
- 每个应用必须能独立编译；关闭不需要的框架 feature 时不得影响其他应用。
- 产品间不直接互相依赖；共享能力沉淀到 `crates/`。
- 产品专用数据（如思维导图主题、员工、任务、组织架构）优先定义在对应 app，不写入 `pg-model` 公共内核。

## 3. 归属映射

| 迁移前的业务代码 | 目标归属 |
| --- | --- |
| `pg-model/src/mindmap.rs` | `apps/graphite-mindmap/src/model.rs` |
| `mindmap/layout.rs` | `apps/graphite-mindmap/src/layout.rs` |
| `mindmap/folding.rs` | `apps/graphite-mindmap/src/folding.rs` |
| `mindmap/movement.rs` | `apps/graphite-mindmap/src/movement.rs` |
| `canvas_view/mindmap.rs` | `apps/graphite-mindmap/src/interaction.rs` |
| 思维导图快捷键 | 产品自己的快捷键注册 |
| 思维导图 Agent 工具 | 产品自己的工具注册 |
| `EmployeeNode` / `TaskNode` / `CompanyMeta` | `apps/graphite-company/src/` 业务模型 |

注意：不能只移动文件。折叠等功能需要先通过框架通用接口重新接入，不能继续直接访问 `Document` 内部状态。

## 4. 迁移顺序

1. 保留当前三个工作树：`graphite`、`graphite-mindmap`、`graphite-employees`，不删除、不重建、不急着合并。
2. 在 `graphite` 框架工作区继续移除产品专用逻辑，完善通用接口。
3. 框架改进与产品代码移除分别提交，方便其他分支选择性同步。
4. 在 `graphite-mindmap` 工作树将思维导图业务集中到 `apps/graphite-mindmap`。
5. 在 `graphite-employees` 工作树将员工/任务/组织架构集中到 `apps/graphite-company`。
6. 产品代码完成独立迁移后，再统一合入 `main` 并做完整回归。
7. 迁移期间可使用 `git cherry-pick <框架改进提交>` 选择性同步兼容的框架提交。

## 5. 当前进度

- [x] 建立 `apps/` 顶层目录
- [x] 将通用桌面应用从 `crates/pg-app` 迁到 `apps/graphite-editor`
- [x] `apps/graphite-editor` 作为 workspace 成员，`pg-app` 包名暂保持不变
- [x] `apps/graphite-mindmap` 在思维导图工作树中建立：应用层 `crates/pg-app` 已迁入，业务模型仍待从 `pg-model` 继续迁出
- [ ] `apps/graphite-company` 在员工工作树中建立并迁移
- [ ] 三个应用独立构建与回归验证

## 6. 框架分支的复用入口

- `31d074c` 将编辑器迁到 `apps/graphite-editor`，保留包名 `pg-app`。[行数检查](../scripts/check_file_lines.py)覆盖 `crates/` 和 `apps/` 下各级 `src/`，跳过 `target/`。
- `d84f56e` 保留子树交互，引入 [移动规划](../crates/pg-model/src/operation.rs)、[工具目录](../crates/pg-tool-api/src/lib.rs)和 [Agent 分发接口](../crates/pg-agent-core/src/tool.rs)。工具的具体实现、注册与画布端口归编辑器宿主。
- `145f6b6` 移出导图业务。需要保留导图实现的产品应先完成业务迁移，再接入这一阶段。产品已使用其他应用目录时，按产品目录适配清单和宿主路径。
- `0d0f62c` 修复 `workflow` 测试的工具接口引用。启用工作流时用 `cargo test --locked -p pg-app --features workflow` 验证宿主。

## 7. 相关文档

- [14-BRANCH_STRATEGY.md](14-BRANCH_STRATEGY.md)
- [02-ARCHITECTURE.md](02-ARCHITECTURE.md)
- [18-TARGET_ARCHITECTURE.md](18-TARGET_ARCHITECTURE.md)
- [21-PHASE2_TOOL_ISOLATION.md](21-PHASE2_TOOL_ISOLATION.md)
