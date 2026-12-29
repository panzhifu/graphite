# Graphite 插件开发指南（Runbook）

> 可作为公司技能文档：`skill_id = plugin-development`。员工通过 `company.skill.load(skill_id="plugin-development")` 加载；专用开发项目默认是 `Graphite 插件开发`。

## 1. 开发流程（先写项目，再安装）

员工不能直接写应用配置目录。正确流程：

1. 在已登记的 `Graphite 插件开发` 项目（通常是 `graphite-plugins`）里新建插件目录：
   ```text
   plugins/<name>/
     plugin.toml     # manifest
     plugin.wat      # WASM 文本模块（或编译好的 .wasm）
     README.md
   ```
2. 写入 `plugin.toml` 和模块文件，保存前先用小示例验证。
3. 调用 `company.plugin.install` 安装（需要 `company.plugin.manage` 能力 + 用户审批）：
   ```json
   {"workspace": "<插件开发项目绝对路径>", "path": "plugins/<name>"}
   ```
   工具会校验 manifest、模块路径、WASM 编译和工具声明，只把 `plugin.toml` 与声明的模块文件复制到应用配置的 `plugins/<id>/` 目录（沙箱外由宿主执行），并写 `plugin.install` 审计。
4. 安装后**下一次模型请求**即可看到插件工具。调用插件工具仍需 `company.plugin.use` 能力；`network` 风险工具会触发用户审批，调用写 `plugin.tool.call` 审计。
5. 修改插件后重复执行 `company.plugin.install` 即可覆盖更新。

不要尝试用 `developer.file.write` 或 shell 直接写 `%APPDATA%\graphite\plugins`：沙箱只允许写工作区，且安装必须经过校验。

## 2. `plugin.toml` 格式

```toml
id = "plugin.hello-tool"          # 必须以 plugin. 开头，稳定 ID
name = "Hello 示例"
version = "0.1.0"
description = "说明"
module = "plugin.wat"             # 相对插件目录，禁止绝对路径和 ..

[[tools]]
name = "hello"                    # 小写字母/数字/_/-，同一插件内唯一
label = "打招呼"
description = "给模型看的工具说明"
risk = "read"                     # read | write | network | shell
parameters = { type = "object", properties = { name = { type = "string" } }, additionalProperties = false }
```

最终工具名为 `plugin.<插件名>.<tools.name>`，例如 `plugin.hello-tool.hello`。

### 声明 UI 面板

插件可以声明宿主渲染的声明式面板（不是任意 GPUI 代码），需要在 manifest 打开能力并列出面板：

```toml
[capabilities]
register_panel = true

[[panels]]
id = "hello"                # 面板本地 ID；最终 ID 为 plugin.<插件名>.panel.<id>
title = "Hello 示例"
description = "面板说明"
```

模块需要导出 `panel(ptr: i32, len: i32) -> i32`：输入是 bincode `PanelRequest { panel, action, payload }`（`panel` 是全 ID，`action` 是按钮 id 或为空，`payload` 为可选字符串），把 UTF-8 JSON `PanelDescriptor` 写回 `ptr` 并返回字节数：

```json
{
  "title": "Hello 插件",
  "description": "可选说明",
  "blocks": [
    {"type": "heading", "text": "标题"},
    {"type": "text", "text": "正文"},
    {"type": "list", "items": ["条目一", "条目二"]},
    {"type": "table", "columns": ["列1", "列2"], "rows": [["a", "b"]]},
    {"type": "key_value", "items": [{"key": "插件", "value": "hello-tool"}]},
    {"type": "divider"},
    {"type": "button", "id": "refresh", "label": "刷新面板", "payload": null}
  ]
}
```

宿主在「插件」面板（左侧导航）中渲染这些块；点击 button 会用 `action = button.id` 再次调用 `panel`，用返回的新描述符刷新面板。`capabilities.register_panel = true` 是必须的边界校验；未声明 `panel` 导出的模块在安装时会失败。示例见 `plugins/template/hello-tool/`。

## 3. WASM 插件 ABI

宿主用 `wasmi` 实例化模块，每个工具调用都使用全新的 store。所需的导出：

- `memory`：WASM 内存导出。
- `alloc(size: i32) -> i32`：为输入缓冲区分配内存；宿主把 bincode 编码的请求写入该指针。
- `tool_call(ptr: i32, len: i32) -> i32`：读取 `ptr..ptr+len` 的 bincode `PluginToolCallRequest { tool: String, arguments: String }`，把 UTF-8 JSON 结果写回 `ptr` 指向的缓冲区，返回结果字节数（返回 0 视为无结果/错误）。`arguments` 是 JSON 字符串，需要自行解析或用宿主能力转发。
- 可选导出：`validate`、`schemas`、`render`（与画布节点相关；纯工具插件可以不导出）。

宿主导入（`env` 模块）：

- `web_search(req_ptr, req_len, out_ptr, out_cap) -> i32`：只有 `capabilities.network = true` 才可用；请求为 bincode `PluginToolCallRequest`，返回 Bing 搜索结果的 UTF-8 JSON。
- 目前没有 `shell`、`read_graph`、`write_graph` 等宿主导入；这些能力项留作 manifest 声明，尚未在 WASM 运行时实现。

最小可工作示例：`plugins/template/hello-tool/plugin.wat`（固定 JSON 返回）和 `plugins/web-search/plugin.wat`（转发 `env.web_search`）。

## 4. 安装工具 `company.plugin.install`

参数：

| 参数 | 必填 | 说明 |
| --- | --- | --- |
| `workspace` | 是 | 已登记的 active 项目根目录或 linked worktree |
| `path` | 否 | 相对工作区的插件目录，默认 `.`；目录中必须有 `plugin.toml` |

返回 JSON 包含 `installed`、`plugin_id`、`name`、`version`、`tools` 和 `hint`。权限与审批：

- 能力：`company.plugin.manage`（默认仅 L3 总智能体拥有）。
- 风险：`ToolRisk::Shell`，对话中需用户批准；后台自动任务会被拒绝。
- 安装成功/失败都写 `plugin.install` 审计。

## 5. 验证清单

1. 在开发项目中运行现有示例复制：`plugins/hello-tool` 最小、`plugins/web-search` 需要网络能力。
2. 检查 `plugin.toml` 的 `id`、`module`、工具 `name` 与 `risk`。
3. 用 `company.plugin.install` 安装，确认返回的 `plugin_id`/`tools`。
4. 下一轮请求确认工具出现并能调用；`read` 工具无需批准，`network` 工具需要用户审批。
5. 修改后重新安装覆盖，再次调用验证。

## 6. 当前限制

- 只支持 WASM 插件（`.wat` 或 `.wasm`）；编译期原生 `Plugin` 插件不通过此流程动态安装。
- 插件隔离在 WASM 沙箱内，只有 `env.web_search` 宿主导入；不能直接访问文件系统、shell 或画布图。
- 插件工具受 `company.plugin.use` 权限、风险审批与 `plugin.tool.call` 审计约束。
- 插件配置/启用状态由设置页管理；安装不会自动绕过禁用状态。
- 不要绕过 `company.plugin.install` 直接拷贝文件到配置目录。
