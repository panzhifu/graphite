# Magpie Agent for Graphite

让 Magpie 识别并连接 Graphite：Magpie 将本地网关地址、协议和所选模型写入 Graphite 的
配置，Graphite 通过 OpenAI 兼容 provider 使用 Magpie 的模型网关（`/v1`）。

## 安装

在 Graphite 仓库根目录运行：

```powershell
magpie plugin add ./integrations/magpie-agent-graphite
```

然后在 Magpie 的 **Agents** 页面打开 Graphite。连接后可在 Magpie 中切换 Graphite 使用的模型；
断开时 Magpie 会还原 Graphite 原来的配置。

## Magpie Agent 插件怎么写

Magpie 的 Agent 插件是一个普通 npm 包，只需两类文件：

### 1. `package.json` 的 `magpie` 描述

```json
{
  "name": "magpie-agent-graphite",
  "version": "0.2.0",
  "type": "module",
  "main": "./index.mjs",
  "magpie": {
    "name": "Graphite",
    "icon": "data:image/svg+xml;base64,...",
    "agent": "./graphite.agent.mjs",
    "summary": {
      "zh": "在 Magpie 中连接本机 Graphite……",
      "en": "Connect local Graphite in Magpie……"
    }
  }
}
```

- `magpie.agent` 指向 **moejs sandbox** 中的 Agent 描述模块（不能使用 Node API、文件系统或 import）。
- `magpie.name` / `magpie.icon` 是 Agents 页显示的名称和图标。
- `main` 指向可选的插件宿主入口（Bun/Node 环境，可用 `node:fs`、`node:path`），在插件加载时执行一次性准备（本插件用它创建 Windows 配置目录 junction）。

### 2. `graphite.agent.mjs`：描述 + `connect()`

```js
export const agent = {
  id: "graphite",
  name: "Graphite",
  icon: ICON,
  dir: "~/.config/graphite",                 // 配置目录
  config: "~/.config/graphite/config.json",  // 要写入的 JSON 配置文件
  format: "json",
  model: "ai.model",                         // Magpie 把所选模型写到哪个点分路径
  notice: "重新打开 Graphite 的 Agent 面板或重启 Graphite 后生效。",
};

export function connect({ gateway }) {
  if (!gateway?.v1?.trim()) throw new Error("Graphite: Magpie gateway URL is missing");
  return {
    "ai.provider": "openai-compatible",
    "ai.api": "openai-completions",
    "ai.base_url": gateway.v1.trim().replace(/\/+$/, ""),
  };
}

export default { agent, connect };
```

要点：

- Magpie 调用 `connect({ gateway, models })`，把返回对象的**点分键**写入 `config` 指定的 JSON 文件（`ai.provider` 对应 `config.json` 的 `ai.provider`）。
- `gateway.v1` 是 Magpie 本地网关的 OpenAI 兼容地址（如 `http://127.0.0.1:3425/v1`）；`gateway.key` 是 Magpie 发给该 Agent 的 key（Graphite 访问本机回环地址不要求 API Key，所以此处不写）。
- `agent.model` 指定模型字段路径，用户以后在 Magpie 切换模型时 Magpie 会更新该字段；Graphite 的 `ai.model` 即所选模型 ID（例如 `qwenwork/deepseek-flash`）。
- Magpie 自动管理 stash/restore：断开连接时会把 Graphite 的 `ai.provider` / `ai.api` / `ai.base_url` / `ai.model` 恢复原值。
- 若插件需要 MCP、动态路径或跨平台探测，可在 `main` 指向的宿主模块里做文件同步/探测（参考 `magpie-agent-toonflow` 的 `agent.library.mcp` 桥接）。

### 3. `index.mjs`：Windows 路径适配

Graphite 读取配置的位置：

- Linux / macOS：`~/.config/graphite/config.json`
- Windows：`%APPDATA%\graphite\config.json`

Magpie 的 Agent 描述路径支持 `~` 展开；因此 `index.mjs` 在 Windows 下创建目录 junction：

```text
~/.config/graphite  →  %APPDATA%\graphite
```

这样描述里的 `~/.config/graphite/config.json` 在两个平台都能指向真实配置；已存在且指向其他位置的路径不会覆盖。

## 配置效果

连接后 Graphite `config.json` 的 `ai` 字段会变成类似：

```json
{
  "ai": {
    "provider": "openai-compatible",
    "api": "openai-completions",
    "base_url": "http://127.0.0.1:3425/v1",
    "model": "qwenwork/deepseek-flash"
  }
}
```

Graphite 读取该配置后，Agent / 公司对话都走 Magpie 网关；模型上下文窗口会通过网关 `/v1/models` 元数据自动获取。

## 测试

```bash
cd integrations/magpie-agent-graphite
npm test
```

测试覆盖 `connect()` 返回值、缺失网关报错以及 Windows junction 创建/幂等性。
