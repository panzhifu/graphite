# [DOC-060] 图工作流运行时 [已实现：最小内核]

> 状态：最小内核已实现，编辑器与 Agent 集成尚未接入。
> 相关文档：[02-ARCHITECTURE.md](02-ARCHITECTURE.md)、[03-DATA_STRUCTURES.md](03-DATA_STRUCTURES.md)、[04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)。

## 1. 定位

`pg-workflow` 是 Graphite 的**图执行引擎最小内核**。

它回答的问题是：

```text
一张只读图如何被调度执行？
```

它不回答：

```text
用户如何编辑图？
执行结果如何写回画布？
如何接入 LLM / 文件系统 / 网络？
```

这些由上层宿主、插件和 Agent 负责。

核心边界：

- 图真源属于 `pg-model::Document`
- 运行态属于 `pg-workflow::ExecutionState`
- 节点行为属于 `NodeExecutor`
- 画布写入仍只能走 `CommandEngine`
- `pg-workflow` 不依赖 GPUI

## 1.1 可选引入

`pg-workflow` 是**可选 feature**，不是思维导图开发的前置依赖：

- `pg-app` 默认 feature 为空，不引入 `pg-workflow`
- 需要图执行能力时，使用 `--features workflow` 显式开启
- 纯思维导图、画布编辑、导入导出、撤销重做不依赖该 crate
- 二次开发也可以直接依赖 `pg-workflow`，不经过 `pg-app` feature

命令示例：

```bash
# 纯思维导图开发：不编译、不引入 pg-workflow
cargo check -p pg-app

# 工作流 / 漫剧执行能力：显式开启
cargo check -p pg-app --features workflow
```

---

## 2. 数据形状

### 2.1 请求

```rust
pub struct ExecutionRequest {
    pub entry: NodeId,
    pub initial_state: serde_json::Value,
    pub budget: ExecutionBudget,
}
```

`ExecutionBudget` 限制最大步骤数与最大事件数，防止循环图导致无限执行。

### 2.2 执行计划

```rust
pub struct ExecutionPlan {
    pub schema_version: u32,
    pub document: DocumentId,
    pub entry: NodeId,
    pub nodes: BTreeMap<u128, WorkflowNode>,
}
```

`ExecutionPlan::from_document` 从 `Document` 生成只读快照。运行时只消费该快照，不持有 `Document` 可变引用。

### 2.3 运行态

```rust
pub struct ExecutionState {
    pub schema_version: u32,
    pub id: RunId,
    pub document: DocumentId,
    pub entry: NodeId,
    pub status: ExecutionStatus,
    pub current: Vec<NodeId>,
    pub completed: Vec<NodeId>,
    pub state: serde_json::Value,
    pub variables: BTreeMap<String, serde_json::Value>,
    pub budget: ExecutionBudget,
    pub steps: usize,
    pub events: Vec<ExecutionEvent>,
}
```

运行态独立于文档。执行过程中用户继续编辑画布，不影响当前绑定的执行计划。

### 2.4 会话

```rust
pub struct WorkflowSession {
    pub run: ExecutionState,
    pub plan: ExecutionPlan,
}
```

会话把运行态与绑定快照放在一起，便于上层保存、恢复和观察。

---

## 3. 节点执行器

插件或宿主通过 `NodeExecutor` 扩展节点行为：

```rust
pub trait NodeExecutor: Send + Sync {
    fn id(&self) -> &str;
    fn kinds(&self) -> Vec<KindId>;
    fn execute(&self, ctx: &mut NodeExecutionContext<'_>)
        -> Result<NodeOutcome, WorkflowError>;
}
```

`NodeExecutorRegistry` 保证：

- executor id 不重复；
- 一个 `KindId` 只能有一个执行器；
- 执行器不接收 GPUI 类型；
- 执行器不能直接写 `Document`。

执行结果：

```rust
pub enum NodeOutcome {
    Continue { output, next },
    Branch { branch, target, output },
    Wait { reason },
    Finish { output },
    Fail { code, message },
}
```

语义：

| Outcome | 含义 |
| --- | --- |
| `Continue` | 成功后继续；`next` 为空时使用出边 |
| `Branch` | 显式选择一条目标边 |
| `Wait` | 当前节点挂起，下一次 `step` 可重试 |
| `Finish` | 整个运行结束 |
| `Fail` | 当前运行失败 |

---

## 4. Runtime API

```rust
let runtime = WorkflowRuntime::new();

let session = runtime.start(&document, request)?;
let step = runtime.step(&mut session)?;
runtime.run_to_completion(&mut session)?;
```

API 职责：

| API | 职责 |
| --- | --- |
| `start` | 校验入口，构建计划，初始化运行态 |
| `step` | 推进当前 frontier 一次 |
| `run_to_completion` | 连续推进直到完成、等待或失败 |

当前状态机：

```text
Running --step--> Running
Running --step--> Waiting
Running --step--> Completed
Running --step--> Failed
Waiting --step--> Running
Completed --step--> reject
Failed --step--> reject
```

---

## 5. 事件

运行时产生：

- `RunStarted`
- `NodeStarted`
- `NodeCompleted`
- `NodeWaiting`
- `NodeFailed`
- `BranchTaken`
- `RunCompleted`

事件用于观察，不用于修改业务状态。上层可订阅事件来刷新 UI、写日志或触发审批。

---

## 6. 当前范围

已实现：

- `pg-app` 非默认 `workflow` feature
- `pg-workflow` 作为可选依赖，默认不引入
- workspace crate 接入
- 只读 `ExecutionPlan`
- `WorkflowRuntime`
- 节点执行器注册表
- 顺序推进、显式分支、等待、完成、失败
- 步数与事件预算
- 结构化错误 `WorkflowError`
- 测试：成功、分支、失败、预算、未知入口、重复注册

未实现：

- LLM 节点执行器
- Agent 工具节点执行器
- 子图执行器
- 检查点持久化
- 并发节点执行
- UI 运行面板
- 执行结果写回画布

这些应作为后续插件或上层集成完成，不应塞回文档内核。

---

## 7. 后续集成约束

1. LLM / Tool 执行器必须声明能力与权限。
2. 执行器不得直接访问 `AppState`、GPUI 或 `Document` 可变引用。
3. 执行结果如果要成为文档内容，上层必须通过 `CommandEngine` 提交事务。
4. Agent 可以使用运行时启动工作流，但审批语义仍由宿主控制。
5. 持久化运行态必须先定义版本与迁移规则。
