# [DOC-032] 错误处理设计

> 状态：当前实现 + 目标设计  
> 相关规范：[10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)、[04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)

## 1. 目标

错误处理需要回答三个不同问题：

```text
调用者如何知道失败？
用户看到什么？
开发者从日志里看到什么？
```

三者不能混成一个字符串。

## 2. 核心原则

1. 底层模块保留自己的错误类型。
2. 跨公共边界时转换成 `AppError`。
3. 错误码稳定，错误消息可变化。
4. UI 根据错误码本地化，不直接展示技术日志。
5. 日志保留技术细节，但必须脱敏。
6. 失败不能静默吞掉；忽略结果必须写明原因。

## 3. 当前实现 [已实现]

### 3.1 通用错误

定义于 `crates/pg-error/src/lib.rs`：

```rust
pub struct AppError {
    pub code: ErrorCode,
    pub severity: ErrorSeverity,
    pub message: String,
    pub source: Option<Box<dyn std::error::Error + Send + Sync>>,
    // fields / contexts 附加结构化上下文
}

pub type AppResult<T> = Result<T, AppError>;

pub trait StructuredError {
    fn code(&self) -> ErrorCode;
    fn fields(&self) -> BTreeMap<String, String>;
}
```

当前能力：

- `ErrorCode` 枚举（稳定字符串码，见第 6 节）
- `ErrorSeverity`：Info / Warning / Error / Fatal，默认级别随错误码
- `StructuredError`：底层错误自定义错误码与字段，`AppError::from_structured` 转换
- `with_severity` / `with_source` / `with_field` / `context` 构造器
- `chain()` 输出完整错误链

### 3.2 模型错误

定义于 `pg-model`：

```rust
pub enum EngineError { Plugin(ValidationError), Document(Conflict) }
pub struct ValidationError { pub reason: String }
pub enum Conflict { /* 版本冲突、ABAC 拒绝等 */ }
```

`CommandEngine::submit` 返回 `EngineError`；插件校验失败与文档冲突分离。

### 3.3 Agent 错误

旧 `pg-agent-core::AgentError` 已随 crate 删除。重建时按 `StructuredError` 模式新增（`AGENT_HTTP_ERROR` / `AGENT_STREAM_ERROR` 等码见第 6 节 [设计中]）。

### 3.4 当前差距

| 场景 | 当前行为 | 问题 |
| --- | --- | --- |
| UI 动作失败 | 只写日志（`run_action` 分支） | 用户不知道失败原因 |
| 文件对话框错误 | 尚未接入 | 打开 / 保存宿主集成未完成 |
| 历史重放失败 | `DocumentHistory` 返回 `Conflict`，UI 未消费 | 重放失败时不可见 |
| UI 个别路径 | 直接 `unwrap()` | 可能导致应用崩溃 |
| 日志路径 | 已使用 `pg_log::safe_path` 脱敏 | 保持 |

## 4. 目标错误模型 [设计中]

### 4.1 错误码

```rust
pub struct ErrorCode(&'static str);
```

错误码用于：

- UI 本地化键
- 日志关联
- 测试断言
- 插件和 Agent 稳定的错误处理

命名规则见 [04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)。

### 4.2 严重级别

```rust
pub enum ErrorSeverity {
    Info,
    Warning,
    Error,
    Fatal,
}
```

使用规则：

| 级别 | 含义 | 示例 |
| --- | --- | --- |
| `Info` | 可恢复的提示 | 使用默认配置 |
| `Warning` | 功能可能受限 | 插件禁用 |
| `Error` | 当前操作失败 | 保存失败 |
| `Fatal` | 应用无法继续 | 关键运行时初始化失败 |

### 4.3 目标 `AppError`

```rust
pub struct AppError {
    pub code: ErrorCode,
    pub severity: ErrorSeverity,
    pub message: String,
    pub source: Option<Box<dyn std::error::Error + Send + Sync>>,
}
```

`message` 是开发用英文技术信息，不直接给用户展示。

## 5. 分层转换 [设计中]

```text
pg-model       Conflict / EngineError / ValidationError
pg-storage     String（待升级为结构化错误）
pg-config      String（经 pg-error 结构化）
pg-agent-core  AgentError（重建中）
                  ↓ 跨公共边界
              AppError（code + severity + source）
                  ↓
          UI 本地化提示 + 日志
```

转换规则：

1. 底层错误保留语义。
2. 公共 API 只返回 `AppResult<T>`。
3. 转换时设置稳定错误码。
4. `source` 保留原始错误链。
5. 不允许把底层错误字符串直接当 UI 文案。

## 6. 错误码清单 [已实现 + 设计中]

以下错误码已在 `pg-error::ErrorCode` 实现：

| 错误码 | 含义 |
| --- | --- |
| `CONFIG_PARSE_FAILED` | 配置解析失败 |
| `CONFIG_READ_FAILED` | 配置读取失败 |
| `CONFIG_WRITE_FAILED` | 配置写入失败 |
| `PROJECT_NOT_FOUND` | 工程不存在 |
| `PROJECT_VERSION_UNSUPPORTED` | 工程版本不支持 |
| `PROJECT_CORRUPTED` | 工程内容损坏 |
| `STORAGE_IO_ERROR` | 存储 IO 失败 |
| `NODE_TYPE_NOT_FOUND` | 节点类型未注册 |
| `UNKNOWN_NODE` | 节点不存在 |
| `UNKNOWN_EDGE` | 连线不存在 |
| `PLUGIN_LOAD_FAILED` | 插件加载失败 |
| `PERMISSION_DENIED` | 权限不足 |
| `COMMAND_REJECTED` | 命令被拒绝（插件 / ABAC） |
| `INVALID_ARGUMENT` | 参数无效 |
| `INTERNAL` | 内部错误（Fatal） |

以下为 Agent 重建时计划新增 [设计中]：

| 错误码 | 含义 |
| --- | --- |
| `AGENT_HTTP_ERROR` | Agent HTTP 请求失败 |
| `AGENT_STREAM_ERROR` | Agent 流解析失败 |

新增错误码必须同步更新本表。

## 7. UI 与日志分工 [设计中]

### 7.1 UI

UI 只展示：

- 错误码对应的本地化标题
- 可操作建议
- 必要时显示文件名

禁止直接展示：

- 堆栈
- Rust 类型名
- 完整请求体
- API Key
- 完整路径

### 7.2 日志

日志必须包含：

```text
timestamp level target error_code message key=value ...
```

示例：

```text
2026-12-11T10:00:00.000+08:00 ERROR graphite STORAGE_IO_ERROR failed to save document path=~/demo.graphite error=permission denied
```

## 8. 第一阶段 [第一阶段]

1. ~~新增 `ErrorCode` 和 `ErrorSeverity`。~~（已实现）
2. ~~为保存、打开、配置、工程版本定义错误码。~~（已实现）
3. 把保存 / 打开失败从"只写日志"改为"日志 + UI 提示"（依赖宿主集成）。
4. 消费 `DocumentHistory` / `CommandEngine` 返回的 `Conflict`，不再忽略。
5. 删除 UI 路径中可直接触发的 `unwrap()`。
6. 为跨层错误转换补测试。

## 9. 暂不实现 [未来]

- 跨错误类型的自动聚合
- 错误上报服务
- 用户可复制的完整诊断包
- 插件错误自动恢复策略

## 10. 验收标准

- 公共 API 不静默失败。
- 每个公共错误都有稳定错误码。
- 同一错误码有中英文 UI 文案。
- 日志中不含密钥或完整家目录路径。
- 保存 / 打开失败可通过 UI 和日志同时确认。
