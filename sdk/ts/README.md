# @ekdys/plugin-sdk

供 Ekdys 插件开发者使用的 ESM 函数与 TypeScript 类型声明。SDK 没有第三方运行时依赖。

## 在插件项目中使用

从 GitHub Release 或 Product checks 的 `ekdys-plugin-sdk` 制品取得 `.tgz`。

### 构建并导出插件

需要 Node.js 24.22.2 或兼容的 24.x 版本，以及 Python 3.11+。安装 SDK 时 npm 会自动安装匹配的构建依赖。SDK 将构建命令打包为一个 `ekdys-plugin.mjs`，并随包提供归档工具。

```sh
npm install --save-dev ./ekdys-plugin-sdk-0.1.1.tgz
npx --no-install ekdys-plugin init
```

初始化创建 `src/client/`，其中包含已声明导航入口、权限列表为空的 `plugin.json`、待实现的 `plugin.ts`，以及空的 `resources/` 和 `languages/`。也可用 `--language js` 创建 JavaScript 入口。填写入口和所需权限后运行 `npx --no-install ekdys-plugin build`。已有项目可以直接运行构建命令。

工具读取 `src/client/` 和 `src/server/` 中的 `plugin.json` 与 `plugin.ts` 或 `plugin.js`。本地开发无需配置仓库，默认输出 `dist/<插件ID>-v<版本>/<目标>/`，可直接作为本地安装目录。可用 `--output DIRECTORY` 自选路径，或用 `--replace` 在新构建成功后替换已有的构建目录。

项目根目录的 `resources/` 可供两个目标共用，资源文件名在每个目标内须唯一。每个目标可在 `languages/index.json` 声明 `fallback` 和 `languages`，并以 `{"locale":"en","messages":{...}}` 提供各语言的词条。工具校验语言目录，并将语言表注入 `EKDYS_LANGUAGES`。声明了导航入口的插件会使用各语言目录的 `title`。

发布到自己的 GitHub 仓库时，初始化时传入实际仓库和标识。服务器目标可加 `--target server`。同一插件的两个目标使用相同的 ID、发布者、版本与来源。

```sh
npx --no-install ekdys-plugin init --id dev.yourname.hello --repository https://github.com/OWNER/REPO --slug hello
```

也可在已有项目的清单中填写 `"repository": "https://github.com/OWNER/REPO#release=hello"`。构建将生成 `dist/hello-v0.1.0/release/`，其中包含归档和 `checksums.json`。将这些文件上传到该仓库的 `plugin-hello-v0.1.0` Release，再将标签页面的完整链接提供给用户。后续版本更新 `plugin.json` 中的版本即可。Windows 使用 `py -3` 或 `python`，其他平台使用 `python3`。可以用 `EKDYS_PYTHON` 指定本机 Python 可执行文件。

### 实时预览插件

安装支持插件预览的 Ekdys 桌面客户端后，在插件源码项目根目录运行 `npm run dev`。已有项目或已有其他 `dev` 脚本时可运行 `npx --no-install ekdys-plugin dev`。初始化和构建只需要 SDK 工具链。

macOS 通过系统登记的应用标识查找，Windows 使用安装器登记的位置，Linux 解析 `PATH` 中的 `Ekdys` 命令。SDK 根据桌面包声明的预览协议选择客户端。便携版或并存多份客户端时，可用 `EKDYS_CLIENT` 指定应用目录（macOS 为 `.app`）或可执行文件的绝对路径。

预览直接读取目标目录的 `plugin.json` 和 `plugin.ts` 或 `plugin.js`，无需先执行 `build`。即使已有 `dist`，预览也只跟踪当前源码和依赖。验收成品目录或压缩包时，请在客户端的插件管理中选择本地安装。

双端插件默认打开 `src/client`。运行 `npm run dev -- --target server` 可预览 `src/server` 声明的 `ui.administration` 管理员设置。只有服务端源码时直接运行 `npm run dev`。管理员窗口使用正式设置组件，调用插件的 `admin` 入口。可用三个虚拟用户测试列表和行操作，或直接在设置页面编辑临时记录。保存源码时保留同一插件的记录和当前分区，重置或关窗时清空。预览期间请手动输入测试词条，文件导入仅在正式页面开放。

看到 `Preview ready` 后即可操作窗口。SDK 监听文件变更，合并连续保存，脚本、清单或资源的输出发生变化时自动重绘。重复保存相同内容会保留原画面。构建失败时查看终端提示，修复后保存即可恢复。关闭窗口或按 Ctrl+C 结束。

默认运行正式入口，直接使用插件自身的初始状态。普通插件和管理员设置可以省略预览数据。预览只使用本地临时状态，外部授权为空。

需要展示联网后的界面时，可在对应目标的 `plugin.ts` 或 `plugin.js` 旁添加一个 `preview.ts` 或 `preview.js`。例如已有处理器 `handle` 从 `workspace.ts` 导出，且它的状态包含 `items`，则开发入口只需为首次绘制提供示例值。

```ts
import type { WidgetHandler } from "@ekdys/plugin-sdk";
import { handle } from "./workspace.js";

const preview: WidgetHandler = input =>
  handle({ ...input, state: input.state ?? { items: ["示例"] } });
Object.assign(globalThis, { handle: preview });
```

保存时会自动切换入口，删除开发入口即可恢复默认预览。两种入口共用清单、资源、语言和处理器协议。正式导出会检查插件依赖，避免意外引入开发入口。真实授权和系统交互通过安装插件验证。

控件处理器首次收到 `state: null` 和 `event: null`。保存后的重绘会带回当前状态和 `event: null`，此时应原样返回该状态。状态结构变化后可在窗口中重置。以下代码可直接放进初始化的客户端入口。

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
