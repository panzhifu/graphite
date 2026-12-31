---
name: pstack-todo-first
description: "Graphite 实现任务先写 TODO 文档再开始写代码。用户要求在本项目实现、修改、重构功能或修复缺陷时使用：先登记 DOC 编号并创建 TODO 文档，再实现并回填验证记录。"
---

# TODO First

在 Graphite 中接到“实现 / 修改 / 重构 / 修复”类请求时，按本流程执行。

1. 阅读 `AGENTS.md`、`AGENT.md` 与相关文档；非平凡任务同时遵循 `pstack-poteto-mode`。
2. 在 `docs/00-DOCUMENT_INDEX.md` 登记下一个 `DOC-xxx` 编号和状态（进行中 / 第一阶段），文件名使用 `docs/<两位序号>-<大写下划线主题>-TODO.md`。
3. 先创建 TODO 文档，再改动代码。文档至少包含：
   - 状态、目标与相关文档
   - 现状差距、边界与数据形状（公共 API、持久化格式、不变量）
   - 分阶段清单（每项用 `- [ ]`）
   - 已知限制与后续阶段
   - 验证命令清单
   - 进度记录（日期、改动、验证命令与真实结果）
4. 实现时按阶段推进，每完成一个阶段就回填 `- [x]` 与进度记录；不得在验证前声称完成。
5. 最终验证按 `AGENTS.md` 顺序执行：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、受影响的 crate 测试；把实际结果写入进度记录。
6. 同步更新 `docs/00-DOCUMENT_INDEX.md` 与相关设计文档的状态。

仅调整文案、格式化或一行拼写修正等不改变行为的极小改动可跳过新建文档，但不得跳过验证。
