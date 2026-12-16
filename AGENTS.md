# [DOC-001] Graphite 开发规则

## Computer Use 使用权限

默认禁止使用 Computer Use（`computer-use`）技能及其桌面、浏览器操作工具。只有用户明确允许时，才可在授权范围内使用。不得将一般开发、测试、验收要求或过去任务的授权视为本次许可。

本规则适用于主会话、独立开发会话、子代理和自动化任务。分发任务时须传达本规则。未获授权时使用源码审查、命令行和项目测试进行验证。若某项验证必须使用该技能，先说明原因并等待用户明确授权，同时继续其他可完成的工作。

## 测试规则

不要每次修改都运行完整 workspace 测试。

默认顺序：

1. 根据本次改动确定受影响的 crate
2. 只测试直接修改的 crate
3. 如果修改的是公共接口，再测试直接依赖它的 crate
4. 只有在用户明确要求、发布前、或跨多个 crate 大范围重构时，才运行完整 workspace 测试

常用命令：

```bash
# 测试单个 crate
cargo test -p <crate-name>

# 检查单个 crate
cargo check -p <crate-name>

# 测试当前 crate 和直接依赖它的 crate
cargo test -p <changed-crate> -p <direct-dependent-crate>
```

当前 crate 依赖关系简表：

```text
pg-geometry
  ← pg-model
  ← pg-interaction

pg-error
  ← pg-model
  ← pg-config
  ← pg-log
  ← pg-shortcuts
  ← pg-interaction

pg-model
  ← pg-storage
  ← pg-history
  ← pg-wasm
  ← pg-plugin-host
  ← pg-interaction
  ← pg-app

pg-config   ← pg-app
pg-log      ← pg-app
pg-interaction ← pg-app

pg-storage / pg-history / pg-shortcuts
  ← pg-app（正式依赖）
pg-wasm / pg-plugin-host ← pg-app（正式依赖：插件管理）
```

示例：

```bash
# 修改 pg-model 后
cargo test -p pg-model
cargo test -p pg-storage -p pg-history -p pg-wasm -p pg-interaction
cargo check -p pg-app

# 修改 pg-app 后
cargo check -p pg-app
cargo test -p pg-app

# 修改 pg-interaction 后
cargo test -p pg-interaction
cargo check -p pg-app

# 修改 pg-shortcuts 后
cargo test -p pg-shortcuts
cargo check -p pg-app
```

不要默认使用：

```bash
cargo test --workspace
```

除非满足以下条件之一：

- 用户明确要求完整测试
- 修改涉及 workspace 配置
- 修改涉及多个 crate 的公共 API
- 准备提交或发布前验证

## Clippy：架构审查员

Clippy 不仅用于代码风格检查，也用于架构审查。

每次实现完成后，至少执行：

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

如果只改了单个 crate，可以先执行：

```bash
cargo clippy -p <crate-name> --all-targets -- -D warnings
```

Clippy 审查重点：

- 是否有不必要的 clone
- 是否有不合理的 `unwrap` / `expect`
- 是否有过深的嵌套
- 是否有 API 设计不符合 Rust 习惯
- 是否有 crate 职责越界
- 是否有本该放到纯逻辑 crate 的代码被写进 `pg-app`
- 是否有 UI 代码直接耦合底层数据结构实现细节

处理原则：

- warning 不应长期保留
- 不要通过 `#[allow(...)]` 掩盖问题，除非有明确理由并写注释
- 公共 API 尽量避免暴露内部实现细节
- 文档内核 `pg-model` 不应依赖 UI
- 绘制逻辑留在 `pg-app`，不修改业务数据
- 输入层 `pg-interaction` / `pg-shortcuts` 不持有业务数据
- 配置层 `pg-config` 不应依赖 UI

## 格式化规则

每次修改 Rust 文件后执行：

```bash
cargo fmt --all
```

提交前执行：

```bash
cargo fmt --all -- --check
```

不要手写格式不一致的代码。

## Lint 规则

每次修改完成后执行：

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

如果只是快速迭代，可以先执行：

```bash
cargo clippy -p <changed-crate> --all-targets -- -D warnings
```

最终验证顺序：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p <changed-crate>
```

只有在发布前或跨 crate 改动时，才使用：

```bash
cargo test --workspace
```

## 单文件行数上限

单个 Rust 源文件不得超过 800 行。

检查命令：

```bash
python -I scripts/check_file_lines.py
```

超限时按职责拆分，不要用移动代码块的方式制造新的巨型文件。拆分后的模块必须各自声明、各自导入，并由 `mod` 正确接入。

最终验证时把该检查加入：

```bash
cargo fmt --all -- --check
python -I scripts/check_file_lines.py
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p <changed-crate>
```

## 代码组织规则

- `pg-app` 只负责组合、交互和 UI 状态
- 纯逻辑优先放到 `pg-geometry`、`pg-model`
- 历史操作放入 `pg-history`
- 配置读写放入 `pg-config`
- 错误处理放入 `pg-error`
- 工程文件读写放入 `pg-storage`
- 动作到命令的映射放入 `pg-interaction`
- 不要把文件 IO、配置解析、复杂算法直接写进 `pg-app/src/canvas_view.rs`
