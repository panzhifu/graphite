# [DOC-095] Agent 语音对话、头顶气泡、任务通知与项目筛修复 TODO

> 状态：[已实现]
> 目标：公司工作台支持选中 Agent 的语音对话与朗读、所有 Agent 的任务气泡、任务状态系统通知与点击定位，并修复项目节点筛选栏按钮换行挤压。
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-093 公司对话流](37-CONVERSATION-HISTORY-TODO.md)、[DOC-041 Agent 核心](09-AGENT_CORE.md)

## 1. Agent 头顶气泡

- [x] 新增线程安全 `SpeechHub`，按员工维护气泡文本、状态（Speaking/ToolProgress/Final）与序号，并通过事件通道唤醒 UI。
- [x] 直接对话流式事件（`TextDelta`、`ToolProgress`、回合结束）写入 `SpeechHub`。
- [x] 后台消息 worker 的 `run_peer_message_stream_with_cancel` 回调写入 `SpeechHub`（文本、工具进度、完成/失败）。
- [x] 3D 场景模型上方渲染气泡叠加层：最多 4 行、宽度受限、选中高亮、不遮挡模型点击；回合结束后 8 秒淡出。
- [x] 气泡只展示自然语言正文和简短工具进度，不展示 reasoning、工具完整输出或敏感参数。
- [x] 非选中 Agent 只冒泡不发声、不接收语音。

## 2. 选中 Agent 语音对话（STT + TTS）

- [x] `VoiceConfig` 新增 TTS 配置字段（`tts_provider` / `tts_voice` / `tts_model` / `tts_base_url`），serde 默认兼容旧配置。
- [x] 新增 `pg-voice` TTS 模块：系统 TTS（Linux `spd-say` / macOS `say` / Windows PowerShell）、OpenAI 兼容 `/audio/speech` 云端合成、音频播放进程管理、取消终止。
- [x] 新增 `TtsController`：仅当前选中 Agent 的自然语言回复进入句子队列并播放；切换选中、取消选中、用户发送消息或开始录音时立即停止并清空。
- [x] 语音快捷键：公司工作台绑定 `Ctrl+Shift+Space`（action `ToggleVoiceInput`），按一下开始录音，再按一下停止并自动发送给当前选中 Agent；无选中 Agent 时提示。
- [x] 复用现有 `VoiceInput`/`SpeechState`，增加快捷键控制方法；录音期间 `Esc` 取消；实时转写面板保留。
- [x] 输入框麦克风按钮保留原“转写插入草稿”行为；快捷键通道自动发送。
- [x] 公司工作台设置新增「语音」页：语音识别配置 + 朗读方式（系统/云端/关闭）、音色、模型、TTS 地址、API Key。

## 3. 任务与系统通知

- [x] `pg_notify::Notification` 增加可选 `action`（点击定位）与 builder。
- [x] `GpuiNotificationSink` 支持点击通知（应用内 Toast 与系统通知）回传 action 队列；保持前台 Toast、非前台系统通知的现有投递规则。
- [x] 新增任务状态通知：`待审阅`、`已完成`、`阻塞`、`已取消`，包含任务标题/负责人/项目，tag `company-task:<id>`，action `task:<id>`。
- [x] 通过 `TaskLedger` 统一持久化出口的观察者触发通知，覆盖工具、任务面板、后台 worker、PR 同步/合并且不重复。
- [x] 点击任务通知激活窗口并打开任务面板定位该任务。
- [x] 窗口不在前台时，选中 Agent 的对话/语音回合完成发送通知（tag `company-chat:<employee_id>`，action `agent:<employee_id>`）；保留现有员工间消息回复通知。
- [x] 公司工作台启动时安装通知 sink，轮询 flush 并消费 action 队列。

## 4. 选中 Agent 左侧任务/对话面板

- [x] 选中 Agent 后左侧面板增加「对话 / 任务」标签；任务标签复用任务面板并按当前 Agent 过滤（可切全部任务）。
- [x] 切换 Agent、打开/关闭左侧标签时保持选中状态；切换/取消选中停止 TTS 并取消录音。
- [x] 现有右侧组织/文档/资产/技能/插件面板保持可用。

## 5. 项目节点筛选栏显示修复

- [x] 项目节点筛选 chip（`全部优先级` 等）加 `whitespace_nowrap()` + `flex_shrink_0()`，文字不再折行溢出固定高度。
- [x] 调整筛选栏布局：左侧筛选组 `flex_1 + min_w_0`，右侧提示 `flex_shrink_0`，窄宽度下整颗 chip 换行而非压缩内部文字。
- [x] 同步保护任务面板的筛选 chip，避免同类问题。

## 6. 验证

- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 定向测试：`pg-config`、`pg-voice`、`pg-notify`、`pg-canvas-ui`、`graphite-company`
- [x] 真实路径复核：气泡/语音/通知/项目筛选；release 构建并安装 `graphite-company`

## 进度记录

- 2026-12-30：创建 DOC-095，确定完整方案（SpeechHub/TTS/快捷键/通知/左侧面板/筛选栏修复）。

- 2026-12-30：实现 SpeechHub（`employee/speech.rs`）：直接对话与后台 peer worker 的文本/工具进度写入气泡状态；3D 场景叠加层渲染模型头顶气泡（8 秒淡出、选中高亮）。
- 2026-12-30：新增 `pg-voice` TTS（`crates/pg-voice/src/tts.rs`）：系统语音（Linux spd-say/espeak、macOS say、Windows PowerShell）与 OpenAI 兼容 `/audio/speech` 云端合成、播放/停止进程；`VoiceConfig` 增加 `tts_provider/tts_voice/tts_model/tts_base_url` 兼容旧配置；`employee/tts.rs` 仅对选中 Agent 按句播放并在切换/用户输入/录音时停止。
- 2026-12-30：公司工作台绑定 `Ctrl+Shift+Space` 语音快捷键并复用 `VoiceInput`：按一下开始录音、再按一下停止并自动发送给选中 Agent，无选中提示；输入框麦克风按钮保留插入草稿；新增公司工作台「语音」设置页（STT/TTS/API Key）。
- 2026-12-30：通知 action 扩展（`pg_notify::Notification.action`、`GpuiNotificationSink` 点击回调队列）；`TaskLedger` 统一出口经 `TaskNotificationObserver` 为待审阅/已完成/阻塞/已取消发送通知（tag `company-task:<id>`、action `task:<id>`）；点击任务通知打开任务面板并定位，点击对话通知选择 Agent；窗口不在前台时选中 Agent 回复完成发送 `company-chat:<id>` 通知。
- 2026-12-30：左侧选中 Agent 面板增加「对话 / 任务」标签（任务标签复用 `TaskPanel` 并按当前员工过滤）；切换/取消选中停止 TTS、取消录音；修复项目节点筛选栏「全部优先级」按钮因缺少 nowrap/flex_shrink 导致的折行溢出，并同步保护任务面板筛选项。
- 2026-12-30：验证：`python -I scripts/check_file_lines.py` 通过；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`pg-config`（18）、`pg-voice`（11）、`pg-notify`（2）、`pg-canvas-ui`（8）测试通过；`graphite-company` 522 passed / 1 ignored / 1 failed（`tool_schema_tests::action_tools_advertise_enums_and_descriptions` 由并行未提交的权限部门动作改动引起，未修改该模块）；DOC-095 新增文件单独 `rustfmt --check --config skip_children=true` 通过；release 构建并覆盖安装 `~/.local/bin/graphite-company`（sha256 `ca839f1b2f41b03733d2a77deae0602427dadf8371f7075bb143f02ff87719f6`）。
