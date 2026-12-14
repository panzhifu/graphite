# [DOC-060] 节点数据传递与执行引擎

> 状态：当前实现 [已实现]
> 相关文档：[02-ARCHITECTURE.md](02-ARCHITECTURE.md)、[05-CANVAS_API.md](05-CANVAS_API.md)、[08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)、[04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)

## 1. 目标

让节点之间能传递数据，并按连接边确定性执行：

```text
上游节点输出端口值
  ↓ 连接边（source out → target in）
下游节点输入端口值
  ↓ 已注册的节点执行器
下游节点输出端口值
  ↓ SetAttribute 命令
文档（可撤销 / 可观察 / 经 ABAC）
```

纯逻辑放在 `pg-dataflow`，数据形状放在 `pg-model`，宿主只负责提交命令。

## 2. 数据结构 [已实现]

`crates/pg-model/src/data.rs`：

```rust
pub enum DataValue {
    Null, Bool(bool), Int(i64), Number(Fixed), Str(String),
    Bytes(Vec<u8>), List(Vec<DataValue>), Map(BTreeMap<String, DataValue>),
}
pub struct PortValues(BTreeMap<String, DataValue>);
```

- `Fixed` 保证跨机器字节级可复现；`BTreeMap` 使序列化顺序稳定。
- `AttrValue::PortValues` 追加在枚举末尾，旧文档仍可加载。
- `ResolvedCommand::set_port_values(node, values)` 走现有 `SetAttribute` 路径，复用逆操作、ABAC 分类（`Write`）与事件日志。
- `Node::port_values()` / `Document::port_values(node)` 只读查询执行结果。

端口名与类型定义仍由 `Port`（`crates/pg-model/src/ports.rs`）承载：`data_type` 为 `"*"` 时接受任意 `DataValue`。

## 3. 端口值传递 [已实现]

`pg_dataflow::transfer::incoming_values(&Document)`：

- 遍历所有边，读取 `Edge::connection()` 的源输出端口值。
- 多个边指向同一输入时，取 `EdgeId` 最大的值（确定性）。
- 目标端口不存在或类型不兼容时忽略该值，不产生错误。
- `apply_incoming` 把传入值合并到每个节点输入端口的默认值之上；未连接输入使用 `Port::default_value`，否则为 `Null`。

## 4. 执行引擎 [已实现]

```rust
pub struct DataflowEngine { /* ExecutionMode */ }
pub enum ExecutionMode { Permissive, Strict }
pub struct ExecutionReport {
    pub order: Vec<NodeId>,
    pub values: BTreeMap<NodeId, PortValues>,
    pub commands: Vec<ResolvedCommand>,
}
```

流程：

1. Kahn 拓扑排序，就绪队列按 `NodeId` 排序打破平局；环返回 `ExecutionError::Cycle`，不挂起。
2. 每个节点执行前，先读取输入端口的默认值，再按边 ID 顺序接收上游输出。优先使用本轮已计算的值，源端口本轮没有输出时才查阅文档中已保存的值。然后调用 `NodeExecutor`。
3. 输出写回该节点端口值，并生成一条 `ResolvedCommand::set_port_values`。
4. 引擎**不修改文档**。宿主调用 `report_transaction` 构造事务，经 `CommandEngine::submit` 提交。

默认 `Permissive` 模式对未注册类型使用 `PassthroughExecutor`（把输入复制到同名输出）；`Strict` 模式返回 `ExecutionError::MissingExecutor`。

## 5. 执行器注册 [已实现]

```rust
pub trait NodeExecutor: Send + Sync {
    fn execute(&self, context: &ExecutionContext<'_>) -> Result<PortValues, String>;
}
pub struct ExecutorRegistry { /* kind → executor */ }
```

- `ExecutorRegistry::register` 对重复 kind 返回 `ExecutionError::DuplicateExecutor`，不允许插件静默覆盖他人语义。
- `ExecutionContext` 只暴露只读输入、节点 ID 和 kind；执行器不接收 `Document` 可变引用或 GPUI 类型。
- 插件/Agent 若要注册执行器，应在激活时调用 `register`，并在文档加载后由宿主重建注册表。

## 6. 不变量

1. 相同图与相同注册表执行两次，`ExecutionReport::commands` 的 bincode 字节完全相同。
2. 有环图不产生任何命令。
3. 引擎不写文档；所有写回都通过命令总线。
4. 执行器失败时返回 `ExecutionError::ExecutorFailed`，本轮不会生成可提交的执行报告，文档保持原状。

## 7. 测试

```bash
cargo test -p pg-dataflow
cargo test -p pg-model
cargo run -p pg-dataflow --example execution_artifact
```

示例中的两个节点依次将输入翻倍。首个节点将默认值 21 变为 42，第二个节点在同一轮接收 42 并输出 84。示例还验证命令写回、撤销和环检测。

## 8. 非目标 [未来]

本阶段不实现：

- 自动布局（后续采用分层有向布局）
- 节点生命周期事件订阅
- 跨文档/远端数据流
- 异步或流式执行器
- 在 UI 中触发执行的按钮与面板
