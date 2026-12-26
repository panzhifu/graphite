# [DOC-032] 错误处理设计

> 状态：已实现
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

1. 底层模块保留自己的错误类型，并实现 `StructuredError`。
2. 跨公共边界时转换成 `AppError`，公共 API 只返回 `AppResult<T>`。
3. 错误码稳定，错误消息可变化；`From<String> for AppError` 已移除，不再用裸字符串跨层。
4. UI 根据错误码本地化，不直接展示技术日志。
5. 日志保留技术细节、字段和错误链，但必须脱敏。
6. 失败不能静默吞掉；忽略结果必须写明原因。

## 3. 当前实现 [已实现]

### 3.1 通用错误

定义于 `crates/pg-error/src/lib.rs`（零业务依赖）：

```rust
pub type AppResult<T> = Result<T, AppError>;

pub struct AppError {
    pub code: ErrorCode,
    pub severity: ErrorSeverity,
    pub message: String,
    pub fields: BTreeMap<String, String>,
    source: Option<Box<dyn StructuredError>>,
    context: Vec<String>,
}

pub trait StructuredError: std::error::Error + Send + Sync + AsAny {
    fn code(&self) -> ErrorCode;
    fn fields(&self) -> BTreeMap<String, String>;
}
```

当前能力：

- `ErrorCode` 枚举（27 个稳定字符串码，见第 5 节；`ErrorCode::ALL` 按声明顺序列出全部错误码）
- `ErrorSeverity`：Info / Warning / Error / Fatal，默认级别随错误码（`default_severity`）
- `StructuredError`：底层错误自定义错误码与字段；`fields()` 约定使用无通配符的穷尽 `match`，新增错误变体会迫使实现方补全字段
- `AppError` 构造器：`new`、`operation_failed`（`Internal` + `Error` 级别）、`from_structured`、`with_severity`、`with_source`、`with_field`、`context`
- `downcast_source::<T>()` 取回具体底层错误，`chain()` 输出顶层到根因的完整错误链
- 每个业务 crate 在本地实现 `From<NativeError> for AppError`，保持依赖图无环

### 3.2 底层错误类型

| crate | 原生错误 | 错误码映射 |
| --- | --- | --- |
| `pg-model` | `Conflict` / `ValidationError` / `EngineError` / `ClipboardError` / `CompositeError` / `GroupError` | `CommandRejected` / `PermissionDenied` / `InvalidArgument` / `ProjectCorrupted` / `ProjectVersionUnsupported` / `RequiredInput` / `UnknownNode` |
| `pg-storage` | 公共 API 直接返回 `AppResult`（`crates/pg-storage/src/error.rs` 集中映射） | `StorageIoError` / `ProjectNotFound` / `ProjectCorrupted` / `ProjectVersionUnsupported` / `StaleData` / `InvalidArgument` |
| `pg-config` | `ConfigStore` 返回 `AppResult`，保留 `source` 与 `path` 字段 | `ConfigParseFailed` / `ConfigReadFailed` / `ConfigWriteFailed` |
| `pg-app` 画布端口 | [`PortError`](../apps/graphite-editor/src/workspace/agent/port.rs) | 端口关闭时返回 `CommandRejected`，提交拒绝时保留引擎错误码 |
| `pg-agent-core` | `AgentError` | `AgentHttpError` / `AgentStreamError` / `InvalidCredential` / `CommandRejected` / `InvalidArgument` / `Internal` |
| `pg-shortcuts` | `KeyParseError` / `ShortcutError` | `InvalidShortcut` / `InvalidArgument` / `ConfigParseFailed` |
| `pg-updater` | `TransportError` / `VerifyError` / `CacheError` | `UpdateFailed` |
| `pg-wasm` | 公共 API 返回 `AppResult` | `PluginLoadFailed` |
| `pg-log` | 公共 API 返回 `AppResult` | `StorageIoError` / `InvalidArgument` / `Internal` |
| `pg-interaction` | `ActionError` | `InvalidArgument` |
| `pg-workflow` | `WorkflowError` | `UnknownNode` / `NodeTypeNotFound` / `InvalidArgument` / `CommandRejected` |

`CommandEngine::submit` 契约保持不变（返回 `EngineError`），在跨层处通过 `From<EngineError> for AppError` 转换；插件校验失败与文档冲突分离。

### 3.3 UI 投影：`UiError`

定义于 `apps/graphite-editor/src/ui_error.rs`。UI 状态只保存轻量、可克隆的投影，不保存 `AppError` 的技术消息或 source 链：

```rust
pub(crate) struct UiError {
    pub(crate) code: ErrorCode,
    pub(crate) severity: ErrorSeverity,
    pub(crate) subject: Option<String>,
}
```

- `UiError::from_app(&AppError)`：经 `pg_log::log_error` 记录一次完整结构化错误，再复制错误码、严重级别和安全主题字段（按顺序取 `file_name` / `canvas_name` / `project_name` / `plugin` / `path`；`path` 只保留文件名，避免展示完整路径）
- `UiError::local(code)` / `with_subject`：UI 侧校验错误（空名称、空输入、凭据缺失等），不依赖底层错误
- `UiError::message()`：`i18n::error_message(code)` 加可选 `: {subject}`；不展示技术消息
- `UiError::into_app_error()`：把本地 UI 校验错误转回 `AppError`，使其能通过 `AppResult` 辅助函数传递
- UI 错误状态已全部改为 `Option<UiError>`：`Workspace.error`、`HomeCanvases.error`、`AppState.edit_error`、`AppState.plugin_error`、`Editor.error`、`UpdatePhase::Error`

### 3.4 本地化

- 11 个语言文件（`apps/graphite-editor/assets/i18n/*.toml`）均包含 27 个 `error_<code_snake_lower>` 文案键
- `apps/graphite-editor/src/i18n/keys.rs` 的 `keys!` 宏是唯一键清单，测试强制所有语言文件键集完全一致且非空
- `i18n::error_message(ErrorCode)` 穷尽匹配全部错误码，测试 `every_error_code_has_a_localized_message` 遍历 `Language::ALL × ErrorCode::ALL` 校验
- 错误码新增或改名时，编译器与上述测试会同时迫使补齐文案

## 4. 分层转换 [已实现]

```text
pg-model      Conflict / EngineError / ValidationError / CompositeError / GroupError
pg-storage    AppResult（error.rs 集中映射 IO / SQLite / 版本 / 损坏）
pg-config     AppResult（保留 source + path）
pg-agent-core AgentError（StructuredError）
pg-app        PortError（StructuredError）
pg-updater    TransportError / VerifyError / CacheError（StructuredError）
                  ↓ 跨公共边界 From<NativeError>
              AppError（code + severity + message + fields + source + context）
                  ↓
      UiError（本地化文案 + 安全 subject） + pg_log::log_error（完整链与字段）
```

转换规则：

1. 底层错误保留语义，不提前拍平成字符串。
2. 公共 API 只返回 `AppResult<T>` 或明确的 `Option<T>`。
3. 转换时设置稳定错误码，并尽量携带可检索字段（`path`、`canvas_id`、`project_id`、`tool` 等）。
4. `source` 保留原始错误链；构造 `AppError` 时使用 `.with_source(error)` 或 `from_structured`。
5. 不允许把底层错误字符串直接当 UI 文案；UI 只按错误码取本地化文本。

`crates/pg-storage/src/error.rs` 提供内部辅助构造器集中处理常见映射：

- `io_at(path, source)` → `StorageIoError`，消息固定、带 `path` 字段与 `source`
- `sqlite(context, error)` → 数据库损坏特征映射 `ProjectCorrupted`，其余映射 `StorageIoError`
- `json(context, error)` / `corrupt(...)` → `ProjectCorrupted`
- `invalid(...)` → `InvalidArgument`，`stale(...)` → `StaleData`，`not_found(...)` → `ProjectNotFound`

## 5. 错误码清单 [已实现]

以下错误码位于 `pg-error::ErrorCode`（顺序与 `ErrorCode::ALL` 一致）：

| 错误码 | 含义 | 默认级别 |
| --- | --- | --- |
| `CONFIG_PARSE_FAILED` | 配置解析失败 | Error |
| `CONFIG_READ_FAILED` | 配置读取失败 | Error |
| `CONFIG_WRITE_FAILED` | 配置写入失败 | Error |
| `PROJECT_NOT_FOUND` | 工程或画布不存在 | Error |
| `PROJECT_VERSION_UNSUPPORTED` | 工程 / 复合块版本不支持 | Error |
| `PROJECT_CORRUPTED` | 工程内容或持久化数据损坏 | Error |
| `STORAGE_IO_ERROR` | 存储 IO 失败 | Error |
| `NODE_TYPE_NOT_FOUND` | 节点类型未注册 | Error |
| `UNKNOWN_NODE` | 节点不存在 | Error |
| `UNKNOWN_EDGE` | 连线不存在 | Error |
| `PLUGIN_LOAD_FAILED` | 插件加载 / 实例化失败 | Error |
| `PERMISSION_DENIED` | 权限不足 | Error |
| `COMMAND_REJECTED` | 命令被拒绝（插件 / ABAC / 冲突） | Error |
| `INVALID_ARGUMENT` | 参数无效 | Error |
| `AGENT_HTTP_ERROR` | Agent HTTP 请求失败 | Error |
| `AGENT_STREAM_ERROR` | Agent 流解析失败 | Error |
| `INVALID_NAME` | 名称无效 | Error |
| `REQUIRED_INPUT` | 必填输入缺失 | Error |
| `INVALID_CREDENTIAL` | API Key 等凭据无效或缺失 | Error |
| `CREDENTIAL_FAILED` | 凭据读写 / 删除失败 | Error |
| `INVALID_SHORTCUT` | 快捷键解析或绑定无效 | Error |
| `CLIPBOARD_EMPTY` | 剪贴板为空 | Error |
| `INVALID_FILE` | 文件或媒体内容无效 | Error |
| `STALE_DATA` | 数据已过期（身份或列表已变化） | Error |
| `NO_OPEN_CANVAS` | 当前没有打开的画布 | Error |
| `UPDATE_FAILED` | 更新检查 / 下载 / 校验 / 安装失败 | Error |
| `INTERNAL` | 内部错误（如序列化失败） | Fatal |

`AppError::operation_failed` 用于只失败当前操作的内部错误，级别为 `Error` 而非 `Fatal`。

新增错误码必须同步更新：`ErrorCode::ALL`、`as_str`、`default_severity`、`i18n::error_message`、11 个语言文件、本表。

## 6. UI 与日志分工 [已实现]

### 6.1 UI

UI 只展示：

- 错误码对应的本地化文案（`i18n::error_message`）
- 可选的单个安全主题（文件名 / 画布名 / 工程名 / 插件名 / 路径的文件名）

禁止直接展示：

- 堆栈
- Rust 类型名
- 完整请求体
- API Key
- 技术消息与 `source` 链

### 6.2 日志

`pg_log::log_error(&AppError)` 写入一条 `Error` 级别结构化日志：

- `target = "pg_error"`
- `message = "[{CODE}] {message}"`
- `fields` 包含原字段 `code`、`severity`、`chain`（`chain()` 以 ` -> ` 连接）
- 同时支持普通 `log` 宏与结构化 `LogEntry` JSON 行（`to_json_line` / `from_json_line`）

示例（字段示意）：

```text
timestamp=2026-12-11T10:00:00.000+08:00 level=ERROR target=pg_error
message=[STORAGE_IO_ERROR] storage I/O failed: ~/demo.graphite
fields: code=STORAGE_IO_ERROR severity=ERROR chain=storage I/O failed: ~/demo.graphite -> permission denied path=~/demo.graphite
```

## 7. 验收现状

- [x] 公共 API 不静默失败，返回 `AppResult` 或明确 `Option`
- [x] 每个公共错误都有稳定错误码；不再使用 `Result<_, String>` 与 `From<String>`
- [x] 底层错误实现 `StructuredError` 并保留 `source` 链
- [x] UI 错误状态使用 `UiError`，按错误码本地化，覆盖 11 种语言
- [x] `pg_log::log_error` 记录错误码、级别、字段与错误链
- [x] 保存 / 打开 / 配置 / 更新 / 凭据 / 插件 / 快捷键失败可通过 UI 和日志同时确认
- [x] `cargo clippy --all-targets -- -D warnings` 与目标测试通过

## 8. 暂不实现 [未来]

- 跨错误类型的自动聚合
- 错误上报服务
- 用户可复制的完整诊断包（含脱敏错误链）
- 插件错误自动恢复策略
- Agent 对话转录行的多语言化（当前仍为界面内展示文案，不进入错误状态）
- 为每个错误码配置独立的可操作建议（当前为统一按错误码文案 + 安全主题）
