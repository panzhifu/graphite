# [DOC-099] 全局 Skill 与常驻 Skill TODO

> 状态：[已实现]
> 目标：补齐早期设计中缺失的全局 Skill 作用域，并支持让员工每轮始终读取指定 Skill 的完整正文。
> 相关：[DOC-078 Agent Skills](24-AGENT_SKILLS.md)、[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-094 Skill 市场](38-SKILL-MARKET-COMPLETION-TODO.md)

## 1. 全局 Skill

- [x] `SkillDocument` / `SkillDraft` / `CompanySkillSummary` 增加 `global: bool`（`serde(default)` 兼容旧文档）。
- [x] `knowledge.rs` 技能目录注入改为 `profile.skills ∪ enabled global skills`，并记录技能 `scope` 属性。
- [x] `company.skill.load` 与 `company.skill.read_file` 对启用且 `global=true` 的技能放行，无需逐个加入 `profile.skills`。
- [x] 全局技能停用后从知识目录与加载路径移除；普通未分配技能仍被拒绝。
- [x] 技能面板「已安装」展示全局状态并提供「设为全局 / 取消全局」操作。

## 2. 常驻 Skill（始终读取）

- [x] `SkillDocument` / `SkillDraft` / `CompanySkillSummary` 增加 `always_load: bool`（`serde(default)` 兼容旧文档）。
- [x] 新增 `knowledge::always_load_skill_prompt`：对已分配技能或全局技能中 `always_load=true` 且启用、正文非空的技能，按 skill_id 排序拼接完整 Markdown。
- [x] 直接对话与后台 peer worker 构建系统提示词时追加「常驻技能（始终生效的参考数据，不授予权限）」段，保证每轮请求都携带完整正文，不依赖查询命中。
- [x] 知识目录条目保留摘要与 `always_load` 元数据，完整正文由常驻 prompt 注入。
- [x] 技能面板「已安装」展示常驻状态并提供「设为常驻 / 取消常驻」操作。

## 3. 管理与兼容

- [x] 新增工具 `company.skill.set_global` 与 `company.skill.set_always_load`（`company.skill.manage`、Write 风险、写审计）。
- [x] `company.skill.search` 返回 `global` / `always_load` 字段。
- [x] 技能安装/市场更新保留已有 `enabled` / `global` / `always_load` 标记；编辑正文保留全局与常驻标记。
- [x] 测试覆盖：全局技能对未分配员工可见且可加载；常驻技能完整正文进入 prompt；停用后隐藏；更新保留标记；全局技能资源可读；非法/未分配技能继续拒绝。
- [x] 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、workspace clippy、`graphite-company-model` / `graphite-company` 测试。

## 进度记录

- 2026-12-31：实现全局与常驻 Skill 字段、知识目录并集、常驻 prompt 注入、`company.skill.load/read_file` 全局放行、管理工具与技能面板开关；补充模型旧文档兼容与测试。
- 2026-12-31：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`graphite-company-model` 30+5 测试、`graphite-company` 528 passed / 1 ignored；release 构建并安装 `~/.local/bin/graphite-company`（sha256 `859feb1c96fc728e4dd4312e0f1b0f7350fc738674406dbcb36da2b827e8fb69`）。
- 2026-12-31：修复输入框发送消息不应触发 TTS：回合 `Bubble` 记录 `speak` 标记，仅语音快捷键自动发送的回合设为 true，输入框/插话与后台 peer 回合不朗读；`SpeechHub::set_speak` 同步当前气泡标记；相关测试通过。
