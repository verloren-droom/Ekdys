# @ekdys/plugin-sdk

使用 TypeScript 或 JavaScript 创建、预览和打包 Ekdys 插件。

## 在插件项目中使用

准备 Node.js 24.22.2 或同系列更新版本。从 [GitHub Releases](https://github.com/verloren-droom/Ekdys/releases) 下载 SDK，将 `.tgz` 放在项目的 `vendor/` 目录。在项目根目录运行以下命令。

```sh
npm install --save-dev ./vendor/ekdys-plugin-sdk-0.1.1.tgz
npx --no-install ekdys-plugin init --name dev.example.counter
```

### 插件入口

将下面的计数器写入 `src/client/plugin.ts`。初始化时已生成导航入口。

```ts
import type { WidgetHandler } from "@ekdys/plugin-sdk";

const handle: WidgetHandler = ({ state, event }) => {
  const count = (typeof state === "number" ? state : 0) + (event?.action === "add" ? 1 : 0);
  return {
    capability: "host.echo",
    payload: {
      widgetVersion: 1,
      state: count,
      view: { text: String(count), actions: [{ id: "add", label: "+1" }] },
    },
  };
};
Object.assign(globalThis, { handle });
```

### 实时预览插件

安装支持预览的 Ekdys 桌面客户端后，运行 `npm run dev`。看到 `Preview ready` 后点击「+1」。修改源码并保存，窗口会自动刷新。关闭窗口或按 Ctrl+C 结束。

预览仅使用本地临时状态。双端项目可用 `npm run dev -- --target server` 预览管理员设置。

### 构建并导出插件

运行 `npm run build`，在 `dist/dev.example.counter-v0.1.0/` 中找到可安装的 `client/` 目录和用于发布的 `release/` 归档及校验清单。

- 用 `package.json` 设置插件名称、版本和仓库，各端的 `plugin.json` 声明权限和入口。
- 初始化时加 `--language js` 可使用 JavaScript。添加服务端时运行 `npx --no-install ekdys-plugin init --target server`。
- 译文放在各端的 `i18n/<语言标签>/<分组>.json`。预览和构建会自动检查译文并生成类型。

### 按需打包与动态调用

固定文件名只打包引用的资源和 `logo.png`。使用动态文件名时会保留该目标可用的全部资源。按名称调用处理器时，用 `const actions = { save, load }` 显式引用，再通过 `actions[key]` 选择。

[开发指南](https://github.com/verloren-droom/Ekdys/blob/HEAD/sdk/ts/GUIDE.md)
