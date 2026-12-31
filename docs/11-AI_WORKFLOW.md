# [DOC-051] Graphite Agent 开发规范

> 来源：Cursor 开源插件 `cursor/plugins/pstack`  
> 适配目标：作为 Graphite 仓库的 AI Agent 开发规范，而不是运行时功能。

> 开发与验收默认使用源码审查、命令行和项目测试。只有用户明确允许时才可使用 Computer Use（`computer-use`）技能及其操作工具。此限制同样适用于子代理和自动化任务，详见 [开发规则](../AGENTS.md#computer-use-使用权限)。

## 1. 目标

本规范约束 AI Agent 如何修改 Graphite 代码：

```text
写得更少
写得更深
用真实证据验证
不为旧实现保留临时兼容层
让结构承载规范，而不是让提示词承载规范
```

pstack 的三层结构在本项目中变为：

```text
Principle  原则  → 决策触发器
Skill      技能  → 可直接调用的项目级操作说明
Playbook   流程  → 本仓库不同任务类型的执行顺序
```

## 2. 必读文档

Agent 在开始非平凡任务前，必须按顺序阅读：

```text
AGENTS.md
AGENT.md
docs/02-ARCHITECTURE.md
docs/04-API_PRINCIPLES.md
docs/05-CANVAS_API.md
docs/01-PLATFORM_DESIGN.md
docs/03-DATA_STRUCTURES.md
docs/09-AGENT_CORE.md
docs/11-AI_WORKFLOW.md
```

按任务追加：

```text
UI / Dock：apps/graphite-editor/src、docs/05-CANVAS_API.md
Agent：docs/09-AGENT_CORE.md（Agent 核心与宿主工具分发）
配置：crates/pg-config、docs/02-ARCHITECTURE.md
日志：crates/pg-log、docs/07-LOGGING.md
存储：crates/pg-storage、docs/03-DATA_STRUCTURES.md
错误处理：docs/06-ERROR_HANDLING.md
扩展 / 插件：docs/08-EXTENSIBILITY.md
文档状态：docs/10-STATUS_CONVENTIONS.md
Agent Skill / 工具规范：docs/24-AGENT_SKILLS.md
```

## 3. 已安装 Skills

项目级 skills 位于：

```text
.agents/skills/
```

Claude Code 通过 `.claude/skills/` 中的真实目录副本加载同一组 skill：

```text
.agents/skills/<skill-name>/SKILL.md  (内容来源)
.claude/skills/<skill-name>/SKILL.md  (Claude Code 注册副本)
```

不要使用符号链接或 junction，新版 Claude Code 会跳过它们。
`.agents/skills/` 是唯一内容来源；新增、删除或重命名 skill 后，必须同步更新 `.claude/skills/` 副本。

已安装：

```text
/pstack-poteto-mode
/pstack-architect
/pstack-feature
/pstack-bug-fix
/pstack-refactoring
/pstack-verification
/pstack-prove-it-works
/pstack-no-comments
/pstack-fix-root-causes
/pstack-boundary-discipline
/pstack-type-system-discipline
/pstack-migrate-callers
/pstack-tdd
/pstack-benchmark-checklist
/pstack-correct
/pstack-show-me-your-work
/pstack-figure-it-out
/pstack-blast-radius
/pstack-no-prose
/pstack-how
/pstack-why
/pstack-recall
/pstack-todo-first
```

这些是开发规范工具，不是 Graphite 运行时功能。

## 4. 任务到 Skill 的映射

| 任务 | 必须先使用 |
| --- | --- |
| 任何非平凡任务 | `/pstack-poteto-mode` |
| 任何实现 / 修改 / 重构 / 修复请求 | 先写 TODO 文档：`/pstack-todo-first` |
| 新增公共 API / 跨 crate 改动 | `/pstack-architect` |
| 新行为 | `/pstack-feature` |
| Bug | `/pstack-bug-fix` + `/pstack-fix-root-causes` |
| 重构 / 删除旧 API | `/pstack-refactoring` + `/pstack-migrate-callers` |
| 完成前验证 | `/pstack-verification` + `/pstack-prove-it-works` |
| 清理注释 | `/pstack-no-comments` |
| 公共 API 边界 | `/pstack-boundary-discipline` |
| 数据结构设计 | `/pstack-type-system-discipline` |
| 有稳定复现的 bug | `/pstack-tdd` |
| 性能数字 | `/pstack-benchmark-checklist` |
| 重复纠正同类错误 | `/pstack-correct` |
| 长任务决策轨迹 | `/pstack-show-me-your-work` |
| 没有现成 playbook | `/pstack-figure-it-out` |
| 小改动影响面分析 | `/pstack-blast-radius` |
| 文档 / skill / rules 精简 | `/pstack-no-prose` |
| 解释当前系统如何工作 | `/pstack-how` |
| 解释历史决策原因 | `/pstack-why` |
| 中断后恢复上下文 | `/pstack-recall` |

## 5. 核心原则

Agent 必须在最终回复中说明应用了哪些原则，以及它改变了哪个决策。

### 5.1 Laziness Protocol

先删除无用代码，再添加新代码。

### 5.2 Foundational Thinking

先确定核心数据结构、不变量和边界，再写逻辑。

### 5.3 Subtract Before You Add

新增能力前，先删除过时兼容层、重复实现和死代码。

### 5.4 Outcome Oriented Execution

直接收敛到目标设计，不保护临时兼容状态。

### 5.5 Migrate Callers Then Delete Legacy APIs

迁移所有调用方，并在同一波删除旧 API。

### 5.6 Boundary Discipline

在边界校验，信任内部类型。

### 5.7 Type System Discipline

让非法状态不可表示，不把 GPUI 内部类型暴露给插件或 Agent。

### 5.8 Prove It Works

运行真实功能，读取真实输出，检查 diff，不能只说“编译通过”。

### 5.9 Fix Root Causes

先复现和追踪，再在第一个出错点修复。

### 5.10 Sequence Verifiable Units

每个小单元结束前做一次检查，再做下一步。

### 5.11 Encode Lessons In Structure

重复两次的规范应变成 lint、脚本、检查或类型约束。

## 6. 执行流程

非平凡任务流程：

```text
1. 读取必读文档
2. 匹配任务类型
3. 说明方案；架构级改动先等用户确认
4. 写出 todo
5. 按 skill / playbook 执行
6. 每步验证
7. 最终运行 `/pstack-verification` 与 `/pstack-prove-it-works`
8. 回复中列出：
   - 改了什么
   - 验证命令与结果
   - 应用的原则
   - 每个原则改变了哪个决策
```

## 7. 验证顺序

修改 Rust 文件后：

```bash
cargo fmt --all
cargo clippy -p <changed-crate> --all-targets -- -D warnings
cargo test -p <changed-crate>
```

涉及多个 crate 或公共 API：

```bash
cargo fmt --all -- --check
python -I scripts/check_file_lines.py
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p <changed-crate> -p <direct-dependent-crate>
```

单个 Rust 源文件不得超过 800 行。超限时按职责拆分模块，并确保拆分后的模块正确声明和导入。

不要默认运行：

```bash
cargo test --workspace
```

除非用户明确要求、发布前、或跨 crate 大范围重构。

## 8. 禁止事项

- 不保留无外部兼容需求的旧 API
- 不直接暴露内部可变引用
- 不把 GPUI 内部类型暴露给插件或 Agent
- 不绕过命令总线修改画布
- 不在事件回调里直接修改业务状态
- 不用 `#[allow(...)]` 掩盖 Clippy 架构警告
- 不把“编译通过”当成验证完成
- 不把临时 fallback 当成正式设计

## 9. 与 pstack 原版的关系

本仓库采用 MIT 许可的 `cursor/plugins/pstack` 作为规范来源。

差异：

| pstack 原版 | Graphite 适配 |
| --- | --- |
| Cursor 插件 | Graphite 适配（Claude Code 项目级 skills，内容供 Zed 等编辑器复用） |
| `/poteto-mode` slash command | `/pstack-poteto-mode` skill |
| 多模型路由 | 当前不配置，使用用户选择模型 |
| 24 principles | 提炼为项目规则与 skill |
| Playbooks | 映射到 Graphite 任务类型 |
| 运行时 Agent 提示词 | 不嵌入，规范只给开发 Agent 使用 |

## 10. 维护

当某条规范被重复提醒两次以上：

```text
把它写进 lint / test / script / type
```

只写进文档是最后手段。
