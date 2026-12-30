# [DOC-074] 单工作区的三个独立应用与接入清单

> 三个桌面入口、应用模型与工具共用一个 Cargo 工作区。下面列出成员、依赖边界与验收方法。完整回归状态以对应提交的验证记录为准。

## 1. 选择要改的包

从包含 [Cargo.toml](../Cargo.toml) 和 [Cargo.lock](../Cargo.lock) 的仓库根目录执行命令。先运行 `cargo metadata --locked --no-deps --format-version 1`，按 `packages[].name` 和 `manifest_path` 核对下表，并确认包 ID 位于 `workspace_members`。目录名与包名可以不同。

| 路径 | Cargo 包 | 修改入口 |
| --- | --- | --- |
| `apps/graphite-editor` | `pg-app` | 通用编辑器窗口、交互、文件与项目标签、Agent 和工作流装配 |
| `apps/graphite-mindmap` | `graphite-mindmap` | [导图](23-MINDMAP.md)窗口、主题快捷键、视图和手势 |
| `apps/graphite-company` | `graphite-company` | [员工画布](16-EMPLOYEES.md)、试用界面和工作台宿主 |
| `apps/graphite-notes` | `graphite-notes` | 轻量与复合笔记的编解码、内容校验和编辑命令 |
| `apps/graphite-mindmap/model` | `graphite-mindmap-model` | 树关系、导航、折叠、布局和子树移动 |
| `apps/graphite-company/model` | `graphite-company-model` | 员工、组织、任务、文档和引用的模型与校验 |
| `apps/graphite-company/pg-employee` | `pg-employee` | 无窗口库与命令行工具，负责形象、名册和[试用目录](17-COMPANY-PILOT.md) |

根清单的默认成员不能证明所有入口都能编译。选中一行，在根目录单独构建。下列三条命令也构成集成时的独立构建检查。

```bash
cargo build --locked --package pg-app
cargo build --locked --package graphite-mindmap
cargo build --locked --package graphite-company
```

每条命令应在不构建另两个桌面入口的情况下成功，允许复用相同的库和构建缓存。启动命令见 [README](../README.md)。缺包时核对当前分支、目录和根清单。锁文件不匹配时由集成人检查依赖变更，保留 `--locked` 再验证。

### Windows 本地交付

统一工作区的本地交付目录为 `target/pilot-deliver/`。三个桌面入口分别为 `pg-app.exe`、`graphite-mindmap.exe` 和 `graphite-company.exe`。公司应用另提供命令行工具 `pg-employee.exe`。

切换工作树前，先将启动脚本和 Home 的员工查询路径指向新目录。在仓库根目录运行以下命令即可核对命令行入口，无需打开员工数据库。

```powershell
.\target\pilot-deliver\pg-employee.exe company --help
```

常规 `cargo build` 不会填充此交付目录。`cargo clean` 可能删除其中的程序。请将用户数据、迁移备份和离线工具保存在构建目录之外。

### 分别运行核心自检示例

在根目录按包名和示例名选择入口。三个示例名称不同，工作区同时构建时不会覆盖彼此的产物。

```bash
cargo run --locked --package pg-app --example core_self_check
cargo run --locked --package graphite-mindmap --example mindmap_core_self_check
cargo run --locked --package graphite-company --example company_core_self_check
```

## 2. 判断代码放在哪里

- **产品入口**负责窗口、产品交互、命令装配和工具注册。入口彼此独立，不通过依赖另一个入口、包含其源码或切换运行参数来复用功能。
- **应用模型库**可以被多个宿主显式依赖。例如公司入口可以同时依赖 `graphite-notes` 和 `graphite-mindmap-model`，复用笔记编码和导图规则，无需编译导图窗口。模型库不依赖桌面入口。共用的业务逻辑仍放在 `apps/`。
- **框架**只提供通用能力。`crates/` 不依赖 `apps/`，也不解释主题、员工或任务。通用几何、文档事务、历史、存储、输入与画布 UI 分别归对应框架包。产品通过公开接口注册规则，禁止直接改写 `Document` 内部状态。
- **可选能力**由各入口装配。三端默认启用 `agent`，`workflow` 可单独选择。通用[工具目录](../crates/pg-tool-api/src/lib.rs)、[Agent 分发](../crates/pg-agent-core/src/tool.rs)和[画布宿主适配](../crates/pg-agent-canvas-host/src/lib.rs)按需组合。产品工具由应用注册。不要依靠同次构建中其他包启用的 feature。

## 3. 接入节点内容（方案 B）

### 框架接口 [已实现]

[节点定义](../crates/pg-model/src/node.rs)中的 `Node` 公开 `content: NodeContent`。`pg_model::NodeContent` 只有两个公开字段，`version: u32` 表示应用编码版本，`data: Vec<u8>` 可保存任意字节。默认值为版本 0 和空字节。框架没有业务枚举或 JSON 要求，也不保留第二套 `NodePayload`。属性中不要重复存放正文。

### 应用适配 [第一阶段]

1. **先选行为。** `kind` 标识可复用的交互和渲染方式。公司模型用 `DISPLAY_CARD` 展示员工、引用和组织，用 `TEXT_CARD` 处理任务和文档。应用解码后检查业务内容与行为是否匹配。不要给每种业务对象各分配一个编号，也不要全部写成 kind 10 再从字段猜测类型。
2. **由应用解释。** 应用决定保存正文、外部引用或两者的组合，并负责校验与版本升级。遇到未知行为、未知版本或无法解码的字节，保留原值，禁用不安全的内容编辑。不要用空正文回写。
3. **用命令写入。** 读取节点时同时保存 `document.version_of(id)` 返回的 `u64`。把这个值作为 `expected_version`，将 `ResolvedCommand::SetNodeContent { id, content, expected_version }` 交给现有事务入口。同一事务内紧跟 `AddNode` 写入新节点内容时填 0。发生 `Conflict::VersionMismatch` 时保留草稿并重新读取，不用编码版本代替并发版本。
4. **复制与扩展。** 副本使用新节点 ID，内嵌正文可独立编辑，外部引用仍指向原对象。保存、重开、复制、撤销与重做均须保留未知字节。插件默认看不到正文，宿主通过 `register_with_content` 为指定实例和行为显式授予读取权，声明 `node_kinds` 本身不授予读取权。

### 数据迁移规则

软件日常运行只读写新格式。启动、打开、查询或保存时禁止尝试旧版解析、自动转换或双写。新格式容器内的未知节点内容按上文原样保留。

旧数据由操作者明确启动独立的一次性迁移工具处理。迁移前清点来源、保留原件并验证备份可恢复，迁移结果写入独立目标。按对象逐项核对内容、关联和数量，列出失败、冲突与未处理项。存在未核对项时不得报告全部成功或切换到新库。具体工具和命令以实际交付为准。

切换时保持应用关闭，将工程主画布、恢复副本和工程索引作为一组核验。保留画布的原始修改时间，避免改变恢复副本的新旧顺序。若切换中断，先核对原件并恢复到同一版本，再重新生成切换计划。受 Git 跟踪的旧画布保留原件，从仓库外的迁移目录打开新版副本。

## 4. 从旧目录接入

| 原位置或职责 | 单工作区落点 | 核对项 |
| --- | --- | --- |
| 原 `crates/pg-app` 编辑器 | `apps/graphite-editor` | 继续用包名 `pg-app`，更新构建资源的相对路径 |
| 内核中的笔记与内容块 | `apps/graphite-notes/src/` | 应用校验和编码，内核只传递内容 |
| 原 `pg-model` 的导图规则 | `apps/graphite-mindmap/model/src/` | `lib.rs` 接入规则，`layout.rs`、`folding.rs`、`movement.rs` 分管布局、折叠和移动 |
| 导图手势与命令 | `apps/graphite-mindmap/src/` 和其模型库 | 视图将输入交给模型，移动复用[通用规划](../crates/pg-model/src/operation.rs) |
| 公司内容与工作台 | `apps/graphite-company/model/src/` 和 `apps/graphite-company/src/company_workbench/` | 业务模型、账本和视图分开，[设计稿](12-AGENT_COMPANY_WORKBENCH.md)中的设想逐项验证 |
| 员工工具 | `apps/graphite-company/pg-employee/` | CLI 与界面按配置访问同一隔离目录，真实资料不随源码迁入 |

## 5. 集成接入清单

- [ ] 核对上表七个包、三个桌面二进制目标、单一根锁文件和 workspace 内部路径依赖。确认 `crates/` 只有一份，补齐应用自己的构建资源和测试，不覆盖其他入口。
- [ ] 在依赖已缓存的环境运行 `python -I scripts/check_architecture.py`，核对输出实际覆盖三个入口。按[开发规则](../AGENTS.md)执行格式、[行数](../scripts/check_file_lines.py)与 Clippy 检查。
- [ ] 分别执行第 1 节的三个构建命令。编辑器再用 `cargo check --locked --package pg-app --no-default-features` 检查关闭 Agent 的路径，用 `cargo test --locked --package pg-app --features workflow` 验证工作流组合。
- [ ] 在合成配置、临时数据和独立目标目录下执行下列定向回归。核对每个测试二进制、命中数及跳过原因。忽略项按[试用库隔离验证](17-COMPANY-PILOT.md)另行核对。

```bash
cargo test --locked --package graphite-notes
cargo test --locked --package graphite-mindmap-model
cargo test --locked --package graphite-company-model
cargo test --locked --package pg-employee
cargo test --locked --package pg-app
cargo test --locked --package graphite-mindmap
cargo test --locked --package graphite-company
```

- [ ] 验证编辑器独立文件与项目索引故障、导图折叠和子树移动、公司目录与引用。共用接口变更还需验证受影响的框架包及直接调用方。
- [ ] 将提交号、命令、测试计数、失败和未覆盖项交给集成人。合入与旧工作树处置按[协作说明](14-BRANCH_STRATEGY.md)另行安排。

## 6. 如何读迁移记录

`be121f8` 是本文档迁移的框架基线。后续 `01a6a0d` 提供节点内容接口，`0af8cab` 调整画布宿主，`90a8ca5` 引入应用笔记库，`4d45595` 接入编辑器笔记写入。以上记录只说明对应变更的来源。产品目录到位、三端独立编译、回归通过与合入主分支需要分别核实。

相关背景见 [架构概览](02-ARCHITECTURE.md)、[目标架构](18-TARGET_ARCHITECTURE.md) 和 [工具隔离](21-PHASE2_TOOL_ISOLATION.md)。历史文档中的成员数量与旧路径对应当时的提交。

## 7. 进度记录

- 2026-12-30：`graphite-company` 恢复全 feature 组合构建：agent 专用模块按 feature 门控、`ensure_default_boss` 移到 `company_workbench/bootstrap.rs`、`voice_credential_key` 移到 `workspace/settings_voice.rs`、修复 workflow 未使用参数/导入；`--no-default-features`、`--no-default-features --features workflow`、`--no-default-features --features agent`、`--features workflow`、`--all-features` 的 check/clippy 通过（编辑器与导图的 workflow 构建待后续处理）。
