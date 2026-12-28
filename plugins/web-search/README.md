# 网络搜索插件（`plugin.web-search`）

使用 Bing 搜索网页，为智能体提供 `plugin.web-search.search` 工具。

## 文件

- `plugin.toml`：插件 manifest，声明工具 `search`（风险 `network`）与 `capabilities.network = true`。
- `plugin.wat`：最小的 WASM guest，只把 `tool_call` 转发给宿主 `env.web_search`；网络请求、参数校验、超时与 HTML 解析都在宿主 `pg-wasm` 中完成。

## 安装

```bash
mkdir -p ~/.config/graphite/plugins/web-search
cp plugin.toml plugin.wat ~/.config/graphite/plugins/web-search/
```

重启应用后在「设置 → 插件」中确认 `plugin.web-search` 已加载并启用。

## 使用

在员工对话中让智能体搜索，例如：

```text
帮我搜索 Rust 2026 年的新特性
```

工具参数：

```json
{"query": "Rust 2026 新特性", "limit": 5}
```

- `query`：必填，1–500 字符。
- `limit`：可选，1–10，默认 5。

返回：

```json
{
  "provider": "bing",
  "query": "Rust 2026 新特性",
  "count": 5,
  "results": [{"title": "...", "url": "https://...", "snippet": "..."}]
}
```

## 权限与限制

- 插件必须声明 `capabilities.network = true`，否则宿主返回 `plugin network capability is not enabled`。
- 公司侧需要 `company.plugin.use` 能力（L1/L2/L3 默认拥有）。
- `network` 风险工具在员工对话中会弹出用户审批条；后台消息自动拒绝。
- 每次调用写入 `plugin.tool.call` 审计（不记录查询正文）。
- 搜索请求依次尝试 `https://www.bing.com` 与 `https://cn.bing.com`，单次超时 10 秒。
- 不依赖 API Key；如果网络不可用或 Bing 返回验证页，会返回明确错误。
