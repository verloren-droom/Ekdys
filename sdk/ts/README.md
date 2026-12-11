# @ekdys/plugin-sdk

供 Ekdys 插件开发者使用的 ESM 函数与 TypeScript 类型声明。SDK 没有第三方运行时依赖。

## 在插件项目中使用

从 GitHub Release 或 Product checks 的 `ekdys-plugin-sdk` 制品取得 `.tgz`。

### 构建并导出插件

需要 Node.js 24.22.2 或兼容的 24.x 版本，以及 Python 3.11+。在插件项目中安装 SDK 和构建依赖，然后初始化客户端目标。SDK 将构建命令打包为一个 `ekdys-plugin.mjs`，并随包提供归档工具。

```sh
npm install --save-dev ./ekdys-plugin-sdk-0.1.1.tgz rolldown@1.3.1
npx --no-install ekdys-plugin init
```

初始化创建 `src/client/`，其中包含权限列表为空的 `plugin.json`、待实现的 `plugin.ts`，以及空的 `resources/` 和 `languages/`。填写入口和需要的权限后，运行 `npx --no-install ekdys-plugin build`。已有项目可以直接运行构建命令。

工具读取 `src/client/` 和 `src/server/` 中的 `plugin.json` 与 `plugin.ts` 或 `plugin.js`。默认生成 `dist/my-plugin-v0.1.0/client/` 和 `dist/my-plugin-v0.1.0/release/`。前者可直接在客户端选择安装，后者包含构建归档和 `checksums.json`。项目根目录的 `resources/` 可供两个目标共用，资源文件名在每个目标内须唯一。每个目标可在 `languages/index.json` 声明 `fallback` 和 `languages`，并以 `{"locale":"en","messages":{...}}` 提供各语言的词条。工具校验语言目录，并将语言表注入 `EKDYS_LANGUAGES`。声明了导航入口的插件会使用各语言目录的 `title`。用 `--output DIRECTORY` 可另选一个新输出目录。

发布到自己的 GitHub 仓库时，初始化时传入实际仓库和标识。服务器目标可加 `--target server`。同一插件的两个目标使用相同的 ID、发布者、版本与来源。

```sh
npx --no-install ekdys-plugin init --id dev.yourname.hello --repository https://github.com/OWNER/REPO --slug hello
```

实现插件后运行构建命令，将 `release/` 内的文件上传到该仓库的 `plugin-hello-v0.1.0` Release，再将标签页面的完整链接提供给用户。后续版本更新 `plugin.json` 中的版本即可。Windows 使用 `py -3` 或 `python`，其他平台使用 `python3`。可以用 `EKDYS_PYTHON` 指定本机 Python 可执行文件。

### 插件入口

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
