# [DOC-033] 日志设计

> 状态：当前实现 + 目标设计  
> 相关规范：[10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)、[06-ERROR_HANDLING.md](06-ERROR_HANDLING.md)

## 1. 目标

日志是给开发者和诊断工具使用的技术证据，不是用户提示，也不是业务数据。

一条好的日志应该能回答：

```text
什么时候
哪个模块
发生了什么
关联哪个错误码
关键上下文是什么
```

## 2. 当前实现 [已实现]

### 2.1 实现位置

- `crates/pg-log/src/lib.rs`
- `crates/pg-log/src/logger.rs`

基于 `log` crate，不是 `tracing`。

### 2.2 默认配置

```rust
LogConfig {
    directory: "logs",
    file_name: "graphite.log",
    max_bytes: 1 MiB,
    max_archives: 3,
    level: Info,
}
```

### 2.3 已实现能力

- 安装全局 logger
- 全局日志级别
- 追加写入文件
- 按大小轮转
- 启动时识别并归档非标准日志
- 每条日志写入时间戳、级别、target、消息
- `flush()` 用于退出前刷盘
- panic hook 记录 panic 位置并立即 flush
- `safe_path()` 把家目录前缀替换为 `~`
- 只接收 target 以 `pg` 或 `graphite` 开头的日志

### 2.4 当前日志格式

日志条目 `LogEntry` 含 `seq` / `timestamp` / `level` / `target` / `message` / `fields`，落盘为 JSON 行（`LogEntry::to_json_line`）；错误通过 `pg_log::log_error(&AppError)` 写入，`target = "pg_error"`，`fields` 含 `code` / `severity` / `chain` 及错误自带字段。

示例：

```json
{"seq":12,"timestamp":"2026-12-11T10:00:00.000+08:00","level":"ERROR","target":"pg_error","message":"[STORAGE_IO_ERROR] storage I/O failed: ~/demo.graphite","fields":{"code":"STORAGE_IO_ERROR","severity":"ERROR","chain":"storage I/O failed: ~/demo.graphite -> permission denied","path":"~/demo.graphite"}}
```

### 2.5 当前差距

| 问题 | 位置 | 目标 |
| --- | --- | --- |
| 个别配置日志使用完整路径 | `pg-config/src/store.rs` | 使用 `safe_path()` |
| 日志格式不是结构化 key=value | `pg-log` 当前 formatter | 第一阶段逐步加入 |
| target 不规范 | 主要 `pg_app` / `pg_config` | 按模块分区 |
| 日志文件轮转后没有索引 | 当前日志面板 | 未来增加日志查看器 |

## 3. 日志级别 [已实现 + 规范]

| 级别 | 使用方式 |
| --- | --- |
| `Error` | 当前操作失败或必须人工处理 |
| `Warn` | 可恢复异常、降级行为 |
| `Info` | 关键生命周期事件 |
| `Debug` | 开发诊断，默认关闭 |
| `Trace` | 高频细节，默认关闭 |

不要：

- 用 `Error` 记录正常用户输入
- 用 `Info` 记录高频循环细节
- 用日志代替错误返回值

## 4. Target 分区 [设计中]

```text
graphite       # pg-app 应用入口
pg_model       # 文档内核
pg_storage     # 持久化与同步
pg_config      # 配置
pg_log         # 日志自身
pg_history     # 撤销历史
pg_wasm        # 插件运行时
pg_agent       # Agent 核心（重建后）
pg_plugin      # 插件宿主
pg_panic       # panic 钩子
```

规则：

1. target 表示产生日志的模块，不表示错误归属。
2. 跨层错误在每一层记录时应使用当前层 target。
3. 公共 API 的错误日志必须带错误码。
4. 插件日志 target 使用 `pg_plugin.<plugin_id>`。

## 5. 脱敏规则 [已实现 + 规范]

必须脱敏：

- API Key / token
- Authorization 头
- 完整请求体
- Agent 完整输出
- 用户家目录完整路径

路径统一使用 `safe_path()`：

```text
C:\Users\Alice\project\a.pg.json → ~/project/a.pg.json
/home/alice/project/a.pg.json   → ~/project/a.pg.json
```

文件名可以保留。用户目录名不得保留。

## 6. 错误关联 [已实现]

`pg_log::log_error(&AppError)` 统一记录跨层错误：

- `target = "pg_error"`，`level = ERROR`
- `message = "[{ErrorCode}] {AppError.message}"`
- `fields` 包含 `code`、`severity`、`chain`（从顶层上下文到根因，` -> ` 连接）以及 `AppError` 的结构化字段
- UI 由 `UiError::from_app` 调用 `log_error` 一次，自身只保留错误码、严重级别与安全主题，不重复记录技术链

规则：

1. `code` 来自 [06-ERROR_HANDLING.md](06-ERROR_HANDLING.md) 的 `ErrorCode`。
2. 不包含错误码的失败日志视为不完整。
3. UI 提示使用错误码对应的本地化文案，不复制整条日志。
4. 同一操作在多层记录时，应共享同一个 operation id（后续接入）。

## 7. 第一阶段 [第一阶段]

1. 配置日志调用统一使用 `safe_path()`。
2. 日志记录加入可选 operation id。
3. 失败日志加入错误码。
4. 统一 target 分区。
5. 为 `pg-log` 的轮转和脱敏行为补测试。
6. 在设置页提供日志目录和级别说明。

## 8. 暂不实现 [未来]

- 切换到 `tracing` / OpenTelemetry
- 远程日志
- 结构化 JSON 日志文件
- 日志全文搜索
- 自动打包诊断报告

选择 `log` 的原因：当前实现简单、够用，且没有跨服务追踪需求。只有出现 span / async 追踪需求时才重新评估。

## 9. 验收标准

- 启动、保存、打开、退出都有可追踪日志。
- 错误日志带错误码。
- 日志中找不到 API Key 和完整家目录路径。
- 日志轮转后旧文件仍可读取。
- panic 后日志已 flush。
