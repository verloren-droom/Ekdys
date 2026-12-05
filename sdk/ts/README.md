# @ekdys/plugin-sdk

供 Ekdys 插件开发者使用的 ESM 函数与 TypeScript 类型声明。SDK 没有第三方运行时依赖。

## 在插件项目中使用

下载 Product checks 的 `ekdys-plugin-sdk` 制品，解压得到 `.tgz`，在自己的插件项目中执行：

```sh
npm install --save-dev ./ekdys-plugin-sdk-0.1.1.tgz
```

从 `@ekdys/plugin-sdk` 导入类型和函数。将使用的函数和兼容的第三方库一并打成单文件 `plugin.js`，入口是 `globalThis.handle`。当前默认 JS 后端在隔离 worker 内执行。插件可调用的宿主能力由 Rust 宿主核准。

```ts
import { utf8Bytes, type PluginHandler } from "@ekdys/plugin-sdk";

const handle: PluginHandler = () => ({
  capability: "host.echo",
  payload: utf8Bytes("汉"),
});
Object.assign(globalThis, { handle });
```

示例需要在清单中声明 `host.echo` 并由用户批准。打包后的脚本与依赖合计上限为 1 MiB。插件内可用的标准库和宿主接口由执行后端决定，当前 worker 不提供 Node.js 文件、网络或进程 API。

仓库中的 `sdk/ts/GUIDE.md` 说明构建步骤、当前公开接口、运行约束及合成示例。 [开发指南](https://github.com/verloren-droom/Ekdys/blob/HEAD/sdk/ts/GUIDE.md)
