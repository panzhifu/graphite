# [DOC-052] 单工作区协作与参考项目

> 状态：项目规范  
> 适用于 Graphite 自身的开发和迁移。

## 在同一份源码中开发

在任务指定的仓库和分支工作。一份根 `Cargo.toml`、一份 `Cargo.lock` 和一套 `crates/` 服务三个桌面入口。应用按目录和包名区分。日常开发无需在产品工作树之间合并或 cherry-pick。

1. 用 `git rev-parse --show-toplevel`、`git branch --show-current` 和 `git remote get-url origin` 确认工作位置。分别查看 `git diff --stat` 与 `git diff --cached --stat`，保留并行改动。
2. 从 [DOC-074](22-WORKSPACE_APPS.md) 选择入口、模型或框架包。导图主题、员工资料、笔记格式等业务各自留在 `apps/`。通用能力在 `crates/` 只改一次，同步适配受影响的调用方。
3. 用 `cargo test --locked --package graphite-mindmap-model` 这样的定向命令验证所改包。公共接口还需核对直接使用它的应用与库，按 [DOC-001](../AGENTS.md) 记录命令、命中数和未覆盖项。
4. 在任务授权范围内按职责分组交付，先核查路径与差异。并行迁移时由集成人依次接入，统一处理根清单和锁文件。

## 迁移期间如何判断状态

导图与公司应用已分别位于 `apps/graphite-mindmap` 和 `apps/graphite-company`。在当前工作区核对产品行为，例如[导图](23-MINDMAP.md)的无端口分支与跨链接。当前版本以根清单、独立构建和回归记录为准。

若缺少应用目录或包，向集成人标明缺项和当前提交。三端回归完成后，旧工作树由负责人另行安排处理。本文不代表已合入 `main`，也不授权清理工作树。公司工作台为所管理的外部项目隔离任务的流程单列在 [DOC-063](12-AGENT_COMPANY_WORKBENCH.md)。

## 参考项目管理 [已实现]

参考项目统一放在仓库根目录 `reference/` 目录：

- `reference/` 已被 `.gitignore` 忽略（`/reference/`），不进入版本库，防止仓库体积过大。
- 定期检查本地 `reference/` 目录里有哪些项目：
  - 发现清单外的新项目时，先把它的 GitHub 地址登记到下方清单；
  - 清单中已登记而本地缺失的项目，按清单地址克隆到 `reference/` 下。
- 多设备开发时以本文档清单为准，保证各设备 `reference/` 内容一致。
- 只借鉴设计思路与实现方式，不直接复制代码；注意上游许可证。

### 参考项目清单

| 项目 | GitHub 地址 | 借鉴方向 |
| --- | --- | --- |
| Argus | <https://github.com/Ray-lea/Argus> | GPUI Kit 应用实践：多语言 i18n、主题切换、更新机制（DOC-023 的对齐来源） |
| Magpie | <https://github.com/Blinue/Magpie> | Windows GUI 自动更新：签名清单、后台下载、helper 等待退出后替换并重启 |
| project-graph | <https://github.com/graphif/project-graph> | 节点图思维工具（Pixi.js 无限画布）：节点生长交互、扩展系统、`.prg` 文件格式，思维导图产品的直接参考 |
| DeepSeek Harness | <https://github.com/deepseek-ai/deepseek-harness> | Agent harness：一切皆插件的架构、任务循环、工具协议、上下文与权限模型参考。本机已有源码副本：`/home/noke/Code/folio/reference/dsh`（提交 `e8f7b93a`，0.2.2-rc.2） |

克隆命令（本地缺失时执行）：

```bash
mkdir -p reference
git clone https://github.com/Ray-lea/Argus reference/Argus
git clone https://github.com/Blinue/Magpie reference/Magpie
git clone https://github.com/graphif/project-graph reference/project-graph
```

本机另有相关原型源码副本：`/home/noke/src/dsh-superagent`（<https://github.com/deepseek-ai/dsh-superagent-prototype>），用于参考 DeepSeek Harness 上的上层 Agent 组织方式。

### 清单维护规则

1. 本地 `reference/` 出现清单外的项目 → 先把 GitHub 地址补进本表，再开始借鉴。
2. 清单中的项目本地缺失 → 按上表地址克隆到 `reference/`，不改动参考项目源码。
3. 不再参考的项目 → 从清单移除并删除本地目录。
4. 清单当前只登记了已确认的项目；其他设备 `reference/` 中的既有项目，发现后按本表格式补登记。
