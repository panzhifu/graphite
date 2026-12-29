# Hello 示例插件

最小可运行插件：`plugin.toml` 声明一个只读工具 `plugin.hello-tool.hello` 和一个面板 `plugin.hello-tool.panel.hello`；`plugin.wat` 不依赖任何导入，`tool_call` 返回固定 JSON，`panel` 返回声明式 `PanelDescriptor` JSON。

- 源目录：本目录（位于插件开发项目的 `plugins/hello-tool`）。
- 安装：让 King 调用 `company.plugin.install`，参数：
  ```json
  {"workspace": "<插件开发项目根目录>", "path": "plugins/hello-tool"}
  ```
- 安装成功后下一轮请求可调用 `plugin.hello-tool.hello`，返回：
  ```json
  {"message":"hello from graphite plugin"}
  ```
- 公司工作台左侧「插件」面板中会显示该插件面板；点击「刷新面板」会再次调用 WASM `panel` 导出。
