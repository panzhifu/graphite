# [DOC-071] Graphite 基础服务与故障处理

[DOC-070 目标架构](18-TARGET_ARCHITECTURE.md) 说明系统如何组合。本文可按需要查阅[用户提示与重试条件](#错误如何到达调用者)、[日志与脱敏规则](#日志和数据边界)和[故障验收矩阵](#故障处理与验收矩阵-设计中)。

**保存失败时先确认文件是否已替换。** 替换前写入失败，原文件仍在。替换后索引提交失败，应保留新文件，先核对内容再修复索引。两种情况都可能返回 `STORAGE_IO_ERROR`，单凭错误码无法决定恢复方式。

源码基线为 `8c92558`，工作区范围见 [Cargo 清单](../Cargo.toml) 和 [DOC-020](02-ARCHITECTURE.md)。按 [DOC-050](10-STATUS_CONVENTIONS.md) 标记现状与目标。除下节已采纳的边界外，文中 [设计中] 的内容均为建议，字段、事件名、接口签名、数据库和分包方式待定。

## 已采纳的边界 [设计中]

- [各系统可独立使用](adr/0007-independent-modules.md)。[独立画布](adr/0002-standalone-canvas.md)的打开和另存不应依赖项目索引或 Agent。
- [工具入口](adr/0006-application-tools.md)按调用者分别鉴权。注册、身份绑定、子 Agent 和 Skill 均不能扩大授权。
- [每张画布分别撤销和重做](adr/0003-shared-history.md)。冲突时保留现有内容和历史位置。

## 服务如何协作 [设计中]

建议沿用 [DOC-030 的命令与事件约定](04-API_PRINCIPLES.md)。宿主指装配服务、接收操作并交付结果的桌面程序、命令行程序或业务应用。

| 方向 | 责任与返回值 |
| --- | --- |
| 宿主 → 配置、日志、选用的系统 | 宿主读取配置、安装日志输出，给每次操作分配关联标识。库调用者可自行决定是否初始化文件日志。 |
| 调用者 → 工具入口 → 操作实现 | 接入工具时先按调用者过滤发现结果，执行时重新鉴权。未接入工具系统的画布可直接提交画布命令。已接入的入口故障时拒绝调用，禁止绕过鉴权。业务服务验证对象、版本和权限。 |
| 操作实现 → 文档或存储 | 文档引擎提交画布事务。存储负责文件与索引，返回已完成的步骤。只有实际提交的变更才通知观察者。 |
| 操作实现 → 宿主 → 各输出端 | 保留原生错误，在公共边界转为 `AppError`。宿主根据提交结果决定恢复动作，分别生成用户提示、调用结果和一条安全诊断。 |

`pg-error` 只定义错误结构。`pg-log` 可消费错误，配置和业务模块不依赖桌面窗口或日志文件。观察者要修改数据时重新发起授权操作。沿用现有返回值、文档事件和工作流事件，无需增加全局事件总线或独立日志服务。

## 保存一张画布

### 现有两条写入路径 [已实现]

[保存快捷键](../apps/graphite-editor/src/workspace/shortcuts.rs)触发 [`Workspace::save_current`](../apps/graphite-editor/src/workspace/operations.rs#L264-L293)。工作区同步各窗格后调用 [`try_save_tab`](../apps/graphite-editor/src/project_tabs.rs#L90-L129)。活动标签取引擎里的文档，其他标签取各自文档。只有存储调用成功才清除对应的未保存标记 `dirty`。保存全部时逐张处理，遇错停止，先前成功的画布已保存。

| 路径 | 实际写入顺序 |
| --- | --- |
| 无项目的 [`FileSystemStore::save`](../crates/pg-storage/src/store.rs#L46-L55) | 将[二进制快照](../crates/pg-model/src/snapshot.rs)写入临时文件，重命名到按文档 ID 命名的目标。这里没有项目索引提交步骤。 |
| 已登记画布的 [`SqliteProjectStore::save_canvas`](../crates/pg-storage/src/sqlite_store.rs#L449-L484) | 查路径、编码、核对[文件中的画布 ID](../crates/pg-storage/src/folder/index.rs#L116-L129)，在事务内更新索引行。文件夹项目还会[写入素材并更新关联](../crates/pg-storage/src/folder/assets.rs#L193-L235)。随后[同目录写临时文件、同步并替换](../crates/pg-storage/src/folder/paths.rs#L119-L144)，最后提交数据库事务。 |

文件替换和索引提交分两步完成。后者失败时，`save_canvas` 返回错误，没有恢复旧文件的步骤。[新建画布](../crates/pg-storage/src/folder/mod.rs#L326-L352)有单独的清理逻辑。[DOC-022](12-SQLITE_STORAGE.md) 中有关清理新文件的说明不能套用于覆盖已有文件。当前 UI 只收到通用错误，缺少可直接判断替换进度的字段。

### 独立文件的保存结果与恢复 [设计中]

建议独立保存只要求文件写入成功。应用若同时维护项目索引，额外报告索引状态。保存开始时固定目标、画布 ID、待写快照与版本，保留编辑现场。替换前核对目标身份及自上次读取以来的变化，同 ID 的外部修改也要识别。发现冲突即停止覆盖。

| 确认到的结果 | 画布状态和提示 | 接下来做什么 |
| --- | --- | --- |
| 临时文件写入或同步失败，尚未替换 | 已有目标文件保持原样，首次保存未生成目标文件。保留 `dirty` 和恢复快照。提示“画布未保存。请检查可用空间或另存副本。” | 只清理本次临时文件。已另写的素材单独核对。修复原因后重查目标再重试。 |
| 替换成功，项目索引提交失败 | 新文件已写入，索引可能过期。保留 `dirty`，标记“索引待修复”。提示“画布文件已写入，项目索引更新失败。请修复索引或另存副本。” | 保留新文件，禁止删除或直接重写。重新读取并校验格式、ID 和本次快照内容。吻合时只修复索引和素材关联，复查后解除待修复状态。 |
| 中断后无法判断替换结果，或复查发现另一版本 | 保留 `dirty`，提示“保存结果待核对。请保留当前编辑并检查磁盘版本。” | 保留现场和磁盘文件，提供另存与比较。未确认前不自动重试写入。 |
| 文件已写入，索引无需更新或已核实一致 | 通知此次快照保存完成。内存仍是该版本时清除 `dirty`，之后的新编辑仍显示未保存。 | 仅清理已被本次保存覆盖的恢复快照。普通保存不产生新的撤销单位。 |

索引修复可复用[文件夹扫描与核对](../crates/pg-storage/src/folder/index.rs#L132-L169)。[现有扫描](../crates/pg-storage/src/folder/index.rs#L249-L257)只为索引中原先没有的画布重建素材关联，修复已登记画布还需单独核对关联。只读文件头不能证明内容一致。修复失败时继续允许导出副本，关闭或更新重启前仍提示未完成的保存。

## 错误如何到达调用者

### 原生错误、错误码和显示 [已实现]

[`pg-error`](../crates/pg-error/src/lib.rs) 定义 27 个稳定错误码和 `AppResult<T>`。`StructuredError` 提供 `code()` 和 `fields()`。[`AppError::from_structured`](../crates/pg-error/src/lib.rs#L218-L248) 复制错误码和字段，把技术文本放入 `message`，保留原错误为 `source`。调用层可以追加 `context`。`ErrorSeverity` 有 Info、Warning、Error、Fatal 四级。`INTERNAL` 默认 Fatal，其余默认 Error。`operation_failed` 将单次内部操作失败定为 Error。完整清单见 [DOC-032](06-ERROR_HANDLING.md)。

| 原因 | 映射和现有字段 |
| --- | --- |
| [引擎拒绝文档修改](../crates/pg-model/src/errors.rs#L35-L147) | `EngineError::Document(Conflict::VersionMismatch)` 转为 `COMMAND_REJECTED`，携带 `origin=document`、`node_id`、`expected_version` 和 `actual_version`。插件明确拒绝也返回 `COMMAND_REJECTED`，但 `origin=plugin`。 |
| [存储调用失败](../crates/pg-storage/src/error.rs) | `io_at` 直接构造 `STORAGE_IO_ERROR`，附带 `path` 和底层原因。SQLite 错误按损坏特征映射为 `PROJECT_CORRUPTED` 或 `STORAGE_IO_ERROR`。 |
| [工作流运行中止](../crates/pg-workflow/src/error.rs) | `Cancelled` 和 `NodeFailed` 都映射到 `COMMAND_REJECTED`。运行状态和事件能区分主动取消与节点失败。 |

[`UiError::from_app`](../apps/graphite-editor/src/ui_error.rs) 每次转换都调用 `pg_log::log_error`，只在 UI 状态中保留错误码、严重级别和可选主题。主题依次取文件名、画布名、项目名、插件名或路径末段。[国际化模块](../apps/graphite-editor/src/i18n/mod.rs#L258-L293)按错误码选择文案。`UiError::local` 可单独表示界面输入错误。

### 分类与重试 [设计中]

建议在能判断结果的模块补充有限取值的字段。`operation` 表示动作，`stage` 表示失败步骤，`effect` 说明已生效的部分，例如 `file_replaced` 代表文件已替换。无法确认时标记为 `unknown`。`retry` 表示允许的下一步。存储负责说明文件是否已替换，业务服务负责判断重复执行的后果。宿主不解析技术文本，也不按错误级别直接决定重试或退出。

| 分类与现有码 | 对调用者的说明 | 重试条件 |
| --- | --- | --- |
| 输入不完整，如 `REQUIRED_INPUT`、`INVALID_ARGUMENT` | 指出需修改的输入，保留草稿 | 修正后重新提交，不自动循环 |
| 无权执行或缺少凭据，如 `PERMISSION_DENIED`、`INVALID_CREDENTIAL` | 说明需要授权或重新配置，隐藏未获准的数据 | 权限或配置改变后重新鉴权，不换身份代试 |
| 版本或规则冲突，如 `STALE_DATA`、`COMMAND_REJECTED` | 区分版本变化、规则拒绝和主动取消 | 重新读取并确认差异，规则拒绝须改变条件，取消即停止 |
| 临时故障，如 `AGENT_HTTP_ERROR`、`STORAGE_IO_ERROR` | 说明中断步骤和已生效部分 | 只对已判定为暂时故障且重复执行安全的请求限次退避，允许取消。结果未知先核对 |
| 文档损坏或版本不支持，如 `PROJECT_CORRUPTED`、`PROJECT_VERSION_UNSUPPORTED` | 阻止覆盖，保留原件，提供兼容版本或恢复副本 | 修复或换用兼容版本后再验证 |
| 内部错误 `INTERNAL` | 隔离当前操作。若文档状态已无法验证，停止写入并保留恢复材料 | 先验证状态，禁止自动重放不可逆操作 |

### 各输出端 [设计中]

- **桌面界面**按语言显示结果、影响和下一步。仅在当前用户有权查看时附加对象名。可修正错误靠近输入框，可能丢失编辑的错误阻止静默关闭。
- **命令行**成功数据写标准输出，诊断写标准错误，失败返回非零退出码。机器可读模式提供稳定码、阶段、生效情况、重试条件和关联标识。部分完成不能返回完全成功。
- **Agent 和工作流**仅获得权限范围内的结果、稳定码和许可的恢复动作。拒绝时不暴露隐藏工具、其他调用者权限、原始异常或业务正文。子 Agent 与 Skill 沿用相同规则。

## 拒绝、冲突和撤销

### 实际执行路径 [已实现]

1. **画布权限拒绝。** [`commit_exact_commands`](../apps/graphite-editor/src/app_state.rs#L473-L489) 创建事务。[`submit_silent`](../crates/pg-model/src/engine.rs#L131-L169) 先校验插件，再交给[文档检查](../crates/pg-model/src/document.rs#L165-L212)。策略拒绝产生 `Conflict::Invalid`，原因值 `permission denied` 映射为 `PERMISSION_DENIED`。该事务没有提交，界面设置 `edit_error`。另一路 [`AgentLoop`](../crates/pg-agent-core/src/loop_engine.rs#L311-L359) 在风险策略或审批拒绝时跳过工具执行，追加失败的 `ToolResult`，其输出是文本。
2. **任务版本冲突。** 员工树 `750648e` 的 `apps/graphite-editor/src/company_workbench/ledger.rs` 中，`TaskLedger::apply` 读取修订号，再尝试持久化变更。同目录 `sqlite_task_repository.rs` 的 `update` 在事务中核对修订号。预期为 0、实际为 1 时返回 `STALE_DATA`，携带 `expected_revision`、`actual_revision` 等字段，不覆盖新记录。业务拒绝若已经改变任务状态，`persist` 仍会尝试保存状态，写入失败时保留业务结果码。员工树 `crates/pg-employee/src/main.rs` 将命令行错误写入标准错误并返回失败。
3. **撤销或重做失败。** [引擎](../crates/pg-model/src/engine.rs#L171-L184)调用[文档历史](../crates/pg-model/src/document_history.rs#L262-L324)。空栈返回 `Ok(None)`。撤销先应用逆操作，成功后追加标记并移动位置。另一个[按事务 ID 撤销的入口](../crates/pg-model/src/document_history.rs#L218-L229)要求目标位于栈顶。目标不符或重做缺少原事件时返回 `MissingDependency`，映射为 `PROJECT_CORRUPTED`。[重放中途失败](../crates/pg-model/src/document_history.rs#L6-L23)会恢复可见状态。[桌面入口](../apps/graphite-editor/src/app_state.rs#L625-L653)和 [`pg-history`](../crates/pg-history/src/lib.rs#L54-L73) 都将重放错误记入日志并返回 `false`，调用者难以区分失败与空栈。

### 恢复动作 [设计中]

建议工具入口在发现和执行两处核验权限，拒绝后停止分发，不产生修改历史。任务冲突提示“任务已更新，请刷新后核对差异”，保留本次输入，重新确认后按新版本提交。不能从业务错误直接推断所有状态都未改变。

例如一组修改要撤销两张便签，其中一张已被他人修改。应用先检查整组权限和版本，发现冲突即拒绝，提示“内容已变化，本次未撤销”，保留两张便签、原有 `dirty` 和撤销位置。重做采用相同条件。空栈只禁用操作。执行中失败要恢复整组状态，无法确认恢复完整时暂停写入并提示核对。仅成功时发布变更并移动该画布的历史位置。

## 日志和数据边界

### 记录与轮转 [已实现]

[`pg-config` 默认值](../crates/pg-config/src/model.rs#L157-L195)与 [`pg-log`](../crates/pg-log/src/lib.rs) 一致。默认级别 Info，文件为 `logs/graphite.log`，大小阈值 1 MiB，保留 3 份归档。[文件输出](../crates/pg-log/src/sink.rs)逐行追加 JSON，下一行会超过正数阈值时先轮转，归档从 `graphite.1.log` 开始编号。另有标准错误输出和最近 1000 条记录的内存环形缓冲区。[控制台](../apps/graphite-editor/src/panels/console.rs#L48-L66)从缓冲区读取消息。

[日志入口](../crates/pg-log/src/logger.rs)生成进程内序号 `seq`、Unix 秒数字符串 `timestamp`、级别 `level`、来源 `target`、消息 `message` 和字符串字段表 `fields`。现有两条路径行为不同，核对 [DOC-033](07-LOGGING.md) 时应注意以下差异。

- 普通 `log` 宏按级别和 `pg`、`graphite` 前缀过滤。已安装句柄时，`log_error` 直接调用 `record_structured`，绕过这层过滤，即使设为 Off 也不能据此保证停写。它固定写 ERROR 和 `pg_error`，复制原始字段，附加 `code`、`severity` 和错误链 `chain`。
- `safe_path` 只替换显式传入路径的家目录前缀。[存储错误](../crates/pg-storage/src/error.rs#L9-L17)可能同时在消息和字段中包含路径。panic 钩子还会格式化异常内容，尝试刷新日志并调用原钩子。当前没有覆盖所有出口的脱敏保证。
- 一次权限拒绝可能先由文档和应用分别警告，再由 UI 转换记录错误。文件输出遇到轮转、写入或刷新失败时没有向调用者返回失败状态。

### 每次操作如何记录 [设计中]

1. 宿主在操作开始时生成不含业务信息的 `operation_id`，传给审批、异步任务、存储和同次操作的恢复步骤。自动重试保留同一标识，递增 `attempt`。新的用户操作另取标识。`seq` 只定位一条记录。
2. 业务模块返回错误并补充阶段。宿主只记录一次最终结果。桌面路径可沿用一次 `UiError::from_app` 转换，其他层不重复打印同一错误。后台任务由接收结果的宿主记录，界面重复展示时复用已生成的提示。
3. Error 表示操作失败或需人工处理，Warn 表示可继续的降级，Info 表示启停与关键结果，Debug 和 Trace 只用于显式开启的诊断与细节。正常取消和输入校验无需报错。统一过滤普通与结构化入口，Off 关闭诊断输出。
4. **只放行已知字段和值。** 生产者使用固定消息和受控来源，按需提供 `code`、`severity`、`operation`、操作版本、调用者类别、耗时、`stage`、`effect`、`retry`、`operation_id`、`attempt`。日志入口在分发前检查枚举、标识格式和长度，丢弃未知值。普通消息、panic、启动阶段和标准错误也采用固定模板。安全处理发生在文件、内存和控制台输出之前。
5. `source`、`context` 和原始错误链仅供进程内判断。禁止直接复制整张字段表、自由文本、路径、对象名、业务标识、请求头、凭据、工具参数与返回内容、节点正文、会话或记忆。插件返回的拒绝原因也须转换成受控类别。

以下是索引提交失败时的虚构安全样例。沿用 `LogEntry` 外形，`fields` 中的操作字段为建议值。

```json
{"seq":7,"timestamp":"1800000000","level":"ERROR","target":"pg_error","message":"save incomplete","fields":{"code":"STORAGE_IO_ERROR","operation":"canvas.save","stage":"index_commit","effect":"file_replaced","operation_id":"op-7f2a","attempt":"1"}}
```

### 哪些记录可以独立保留 [设计中]

| 记录 | 归属与用途 |
| --- | --- |
| 诊断日志 | 宿主通过 `pg-log` 排障，可轮转丢弃。丢失日志不改变操作结果。 |
| 业务审计 | 应用按业务要求保存谁获准做了什么及结果，单独控制访问和保留期。应用若要求强制审计，无法保证审计与业务提交一致时应在提交前拒绝操作。 |
| 操作历史 | 目标画布保存撤销单位与位置，供本地撤销和重做。 |
| [`OpLog`](../crates/pg-model/src/oplog.rs) 与[文档事件](../apps/graphite-editor/src/app_state_event_feed.rs) | 文档保留操作及因果依赖，供同步与重建。事件用于观察已发生的变化，界面可以只展示最近一段。 |
| [会话](09-AGENT_CORE.md) | Agent 保留会话事件和工具结果，按会话访问。关闭展示不清空内容。 |
| 长期记忆 | 应用定义可跨会话使用的信息、归属和策略。诊断日志、审计和会话内容都不自动成为记忆。 |

## 启动、运行和关闭

### 桌面应用 [已实现]

1. [`main`](../apps/graphite-editor/src/main.rs#L102-L129) 先加载[配置](../crates/pg-config/src/store.rs#L55-L92)。`path.exists()` 返回假时，配置服务尝试写入默认文件。这个判断不能区分文件缺失与无法检查路径。读取、解析、写入失败分别对应 `CONFIG_READ_FAILED`、`CONFIG_PARSE_FAILED`、`CONFIG_WRITE_FAILED`，配置版本不匹配对应 `PROJECT_VERSION_UNSUPPORTED`。加载返回错误时，入口向标准错误输出诊断，以内存默认值继续。
2. **当前 `pg_log::init` 失败会直接返回，窗口不会打开。** 成功后入口准备快捷键、主题、插件和语言，再创建工作区。
3. [应用状态初始化](../apps/graphite-editor/src/app_state.rs#L116-L123)尝试[打开并迁移](../crates/pg-storage/src/sqlite_store.rs#L41-L57)配置目录下的 `graphite.db`，失败时记录错误并触发 panic。[文件夹项目](../crates/pg-storage/src/folder/mod.rs#L104-L126)另用 `.graphite/project.db`，打开或校验索引时若返回 `PROJECT_CORRUPTED`，会归档原索引，重新打开数据库并扫描项目。

运行中[偏好设置](../apps/graphite-editor/src/workspace/operations.rs#L644-L660)通过 `pg_config::update` 重读、修改并保存，临时文件写好后替换目标。[关闭请求](../apps/graphite-editor/src/workspace/operations.rs#L294-L316)检查未保存标签，用户选择保存时，[保存失败会中止后续动作](../apps/graphite-editor/src/workspace/operations.rs#L471-L480)。应用循环返回后调用 `pg_log::flush`。

### 建议的降级顺序 [设计中]

| 时机 | 故障与处理 |
| --- | --- |
| 配置加载 | 仅在确认文件缺失时创建默认文件。无法检查路径、读取或解析失败、版本不支持时保留原件，禁止用默认值覆盖。加载失败时提示“正在使用临时设置”。授权信息无法确认时禁用相关操作。 |
| 日志初始化 | 文件打不开时保留可用的内存和标准错误输出，允许启动。全局日志安装失败时保留已有接收器，使用独立的安全提示。图形应用在首个窗口说明诊断受限。 |
| 应用数据库初始化 | `graphite.db` 打不开时提示“应用数据库暂不可用，仍可打开和另存独立画布”。保留原库，暂停依赖该库的读写，提供重试。直接从文件读取快照，另存到可写的新路径，无须登记项目。 |
| 项目索引损坏 | 先保留原件。只有确认能从项目清单、画布和素材完整还原的索引才可重建。业务数据库或含唯一状态的文件禁止自动删除、重建或用空库覆盖。无法确定数据来源时按唯一状态保护。 |
| 运行 | 日志写入、轮转或刷新失败时隔离失败的输出端，向其余可用端限频报告一次状态变化，恢复时再通知。所有输出都失败时仅保留内存状态供宿主查询。禁止经故障日志入口递归报错。 |
| 关闭 | 停止接收新修改，等待或取消相关后台写入，逐张处理未保存内容。保存失败允许取消关闭或另存。随后保存工作区和偏好，最后刷新日志。偏好或日志失败分别报告，不能把已完成的画布保存改判为失败。 |

## 其他系统的服务与故障

### 工作区内的服务和事件 [已实现]

| 系统 | 可复用的返回值、事件和限制 |
| --- | --- |
| [国际化](../apps/graphite-editor/src/i18n/mod.rs)与[主题](../apps/graphite-editor/src/theme.rs) | 无法识别的语言标签回退到英语，内置语言文件解析失败会触发 panic。未知配色回退到默认明暗主题，未知明暗模式跟随系统。 |
| [快捷键](../crates/pg-shortcuts/src/keymap.rs)、[交互](../crates/pg-interaction/src/action.rs)与[几何](../crates/pg-geometry/src/camera.rs) | [启动加载](../apps/graphite-editor/src/main.rs#L64-L101)依次尝试配置内绑定、键位文件和默认绑定。动作分发返回 `ActionOutcome`，由宿主执行。相机限制缩放范围。 |
| [插件目录](../crates/pg-plugin-host/src/catalog.rs)与 [WASM](../crates/pg-wasm/src/lib.rs#L134-L184) | 启动构建注册表失败时使用内置集合。渲染失败可返回 `None`。校验明确拒绝时返回 `ValidationError`，但请求编码失败、调用异常或拒绝结果无法解码时会记录错误并返回 `Ok(())`。详见 [DOC-040](08-EXTENSIBILITY.md)。 |
| [工具分发契约](../crates/pg-agent-core/src/tool.rs)与[模型错误](../crates/pg-agent-core/src/error.rs) | [宿主工具上下文](../apps/graphite-editor/src/workspace/agent/tool.rs)通过 `CanvasPort` 访问画布，循环用分发器提供的工具描述构建请求，工具失败可能把错误字符串写入会话。[桌面清单](../apps/graphite-editor/Cargo.toml)仍直接依赖 `pg-agent-core`。 |
| [工作流](15-WORKFLOW_RUNTIME.md) | 桌面可选启用。运行时从[文档生成计划](../crates/pg-workflow/src/plan.rs)，独立管理[执行状态与事件](../crates/pg-workflow/src/runtime.rs)，包括 `NodeFailed` 和 `RunCancelled`。 |
| [软件更新](13-UPDATES.md) | [下载缓存](../crates/pg-updater/src/cache.rs#L66-L115)先写 `.partial`，检查摘要，签名非空时验签。校验失败尝试删除临时文件。[桌面更新流程](../apps/graphite-editor/src/workspace/updates.rs)维护下载、安装和错误状态。 |
| [同步](../crates/pg-storage/src/sync_engine.rs#L174-L242) | 两条路径都先推送，再拉取合并并保存本地。游标路径可先记录推送进度，本地保存成功后才记录拉取进度。版本向量路径按各参与者已有的操作计算差集。 |
| [自动备份](../apps/graphite-editor/src/autosave.rs)与[恢复](../crates/pg-storage/src/recovery.rs#L142-L176) | 项目后台任务发布快照前复查项目、目录、标签、未保存标记和版本。备份成功不清除 `dirty`。恢复预览区分快照不存在、读取失败、数据损坏和画布 ID 不符。 |
| [性能基准](../performance/src/main.rs) | `pg-bench` 构造测试文档并输出耗时，独立于桌面启动和业务保存。 |

### 通知 [已实现]

[`pg-notify`](../crates/pg-notify/src/lib.rs) 只定义平台无关的 `Notification`（标题、正文、级别、可替换 tag）、`NotificationSink` 投递端口和 `NoopSink`，不包含 GPUI、平台 API 或业务状态。业务层和后台 worker 只调用注入的 sink；投递是尽力而为，不阻塞调用方，也不因通知失败改变业务结果。

桌面应用在启动时设置 GPUI 应用身份（`com.graphite.editor` / `com.graphite.mindmap` / `com.graphite.company`），由 `pg-canvas-ui::notification::GpuiNotificationSink` 实现 GPUI 适配：后台线程入队，宿主在主线程用 `Window::push_notification` 投递到 `gpui-component`；窗口聚焦时只显示应用内 Toast，失焦时同时投递系统通知（Windows 由 `gpui-fast-windows` 的 WinRT Toast 与 AUMID 注册实现）。当前公司应用的后台消息 worker 在回复完成后通过该端口通知，同一线程使用相同 tag 替换旧通知。

### 故障处理与验收矩阵 [设计中]

建议用临时目录、合成文档和可控制失败的测试替身。以下是目标验收条件。已有测试只证明各自覆盖的情形。

| 注入的故障或操作 | 预期结果与验证方法 |
| --- | --- |
| 配置缺失、不可读、版本不支持，日志目录不可写 | 分别检查默认文件创建、原件字节保留和受限提示。允许无文件日志启动。可复用[配置测试](../crates/pg-config/src/store.rs#L147-L205)。 |
| 应用数据库无法打开，另测项目索引损坏 | 前者验证原库保留、依赖功能停用，独立画布能打开、另存并重新读回。后者用[索引归档与重建测试](../crates/pg-storage/src/folder/tests.rs#L191-L216)检查原件与重建结果，含唯一业务状态时禁止自动重建。 |
| 同一拒绝经过多层，日志轮转或刷新失败 | 用虚构敏感标记填入消息、字段、原因链和插件输出。检查各输出均无该标记，同一操作只有一条终态。缩小阈值验证[归档序号与环形容量](../crates/pg-log/src/sink.rs#L189-L232)，故障时无递归，原错误仍能返回。 |
| 写临时文件失败，再单独模拟替换成功后索引提交失败 | 比较目标字节、索引、素材关联和 `dirty`。前者仍是旧版，后者读到新版且提示待修复。修复时断言文件未重写，期间新编辑仍未保存。[现有未登记画布测试](../crates/pg-storage/src/folder/tests.rs#L11-L22)只覆盖较早的失败点。 |
| 越权调用、过期任务、分组撤销失败 | 对界面、快捷键、Agent、子 Agent、Skill 与工作流分别撤权，确认未执行、无新增历史。并发写入只保留胜出的版本。让第二项撤销失败，比较两张画布各自的内容和历史位置。 |
| 语言键缺失、无效主题和键位冲突 | [遍历错误码与语言](../apps/graphite-editor/src/i18n/mod.rs#L346-L362)阻止缺失文案发布。运行时用内置短提示和默认主题。键位冲突为 `INVALID_ARGUMENT`，非法按键为 `INVALID_SHORTCUT`，保留有效绑定，确认同一手势最多触发一次修改。 |
| 插件加载失败、渲染失败或必需校验异常 | `PLUGIN_LOAD_FAILED` 隔离到相关插件。渲染回退到占位，重新保存验证未知数据无损。必需校验未完成时阻止写入，禁止据此授予工具权限。 |
| 模型流中断、工作流缺少执行器或用户取消 | `AGENT_STREAM_ERROR` 标记本轮未完成，核对已执行工具，避免重复副作用。缺执行器返回 `NODE_TYPE_NOT_FOUND`，停止相关运行。核对[失败和取消用例](../crates/pg-workflow/tests/workflow_runtime_test.rs)，确认没有隐式写回画布。 |
| 更新下载中断、摘要不符或要求的签名缺失 | 返回 `UPDATE_FAILED`，保留当前程序可用，禁止启动安装程序。安装前重新核验缓存，重启前完成未保存检查。 |
| 推送成功后本地保存失败，或过期备份延迟返回 | 标记远端可能已更新，先核对进度并补存本地，验证重连不重复应用操作。[延迟备份](../apps/graphite-editor/src/autosave.rs#L128-L148)不得覆盖新版本。损坏快照保留原件，验证通过的快照先恢复为副本。 |
