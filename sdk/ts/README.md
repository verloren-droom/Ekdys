# @ekdys/plugin-sdk

供 Ekdys 插件开发者使用的 ESM 函数与 TypeScript 类型声明。SDK 没有第三方运行时依赖。

## 在插件项目中使用

独立开发时，从 GitHub Release 或 Product checks 的 `ekdys-plugin-sdk` 制品取得 `.tgz`。建议原样放在插件根目录的 `vendor/` 中，与 `src/` 同级。也可以自选目录并调整安装路径。Ekdys 仓库内的第一方插件通过 npm 工作区共享 SDK。

### 构建并导出插件

使用 Node.js 24.22.2 或兼容的 24.x 版本。安装 SDK 时 npm 会安装匹配的构建依赖。SDK 的构建命令、归档和预览工具都由同一个 `ekdys-plugin.mjs` 提供。

```sh
npm install --save-dev ./vendor/ekdys-plugin-sdk-0.1.1.tgz
npx --no-install ekdys-plugin init --name dev.yourname.hello --description "向团队成员问好"
```

npm 将本地包的相对路径写入 `package.json` 和 `package-lock.json`，并将 SDK 安装到 `node_modules/@ekdys/plugin-sdk/`。源码按包名 `@ekdys/plugin-sdk` 导入。团队和 CI 在运行 `npm ci` 前需要将同一份压缩包放到约定路径。请把开发依赖放在插件资源目录之外。

初始化生成空的 `src/client/plugin.ts`、预览入口 `preview.ts`、目标清单 `plugin.json` 以及空的 `resources/` 和 `i18n/` 目录。预览入口仅导入正式入口，示例数据按需添加。使用 `--language js` 可创建 JavaScript 入口。在同一项目中运行 `npx --no-install ekdys-plugin init --target server` 即可添加服务端。填写处理器后运行 `npm run build`。已有自定义构建命令时可直接运行 `npx --no-install ekdys-plugin build`。

项目根目录的 `package.json` 统一维护插件信息。初始化时可以通过 `--name`、`--version`、`--author`、`--description` 和 `--repository` 填写，已有值默认沿用。已有 `npm init` 生成的单段小写名称时，工具会为它补上 `dev.example.` 前缀。缺少 `name` 时使用目录名生成。发布前请确认项目标识归属。之后直接编辑该文件即可同步预览和打包。

```json
{
  "name": "dev.yourname.hello",
  "version": "0.1.0",
  "type": "module",
  "author": "开发团队",
  "description": "向团队成员问好",
  "repository": "https://github.com/OWNER/REPO",
  "scripts": {
    "dev": "ekdys-plugin dev",
    "build": "ekdys-plugin build --replace"
  }
}
```

- `name` 使用小写反向域名，项目、安装清单和依赖项共用同一名称。可用 `--name org.team.notes` 直接指定完整标识。
- `version` 使用三段数字版本。修改一次即可同步所有目标和归档。
- `author` 为可选署名，支持字符串 `名称 <邮箱> (网址)` 或对象 `{"name":"开发团队"}`。预览和构建只取公开名称，最多 128 个 UTF-8 字节。空署名自动省略。
- `description` 为可选的单行简介，最多 512 个 UTF-8 字节。空字符串在导出时省略。`repository` 可填写 HTTPS 地址或含 `url` 的 npm 仓库对象，支持 `git+https://` 和 `.git` 后缀。
- `src/client/plugin.json` 和 `src/server/plugin.json` 各自声明清单格式 `formatVersion`、宿主接口 `apiVersion`、权限 `permissions`、贡献 `contributions` 和插件依赖 `dependencies`。npm 依赖留在 `package.json`。
- `init` 自动填写两个协议版本。最小源码清单为 `{"formatVersion":1,"apiVersion":1,"permissions":[]}`。预览和构建均校验声明的版本，缺失或不支持时会提示错误。SDK 分别从 `src/client` 和 `src/server` 读取 `plugin.ts` 或 `plugin.js`，每端只选一个。构建后自动写入 `target`、`main: "plugin.js"` 及资源表。`package.json` 的 `main` 供 npm 模块使用，插件无需填写。
- `resources/` 由两个目标共用，与目标目录下的资源文件名应当互异。各端把译文放进 `i18n/<语言标识>/<分组>.json`，例如 `i18n/zh/workspace.json`。开发预览和构建自动检查译文、生成类型和导航标题。入口用 `import { i18n } from "./i18n/messages.js"` 访问 `i18n.base`、`i18n.select(tag)` 和 `i18n.overrides(render)`。

运行 `npm run build` 生成可直接安装的 `dist/<包名>-v<版本>/<目标>/`，并在同级 `release/` 中生成各目标的 `.tar.gz` 和 `checksums.json`，其中包括包和归档各自的 SHA-256。SDK 和插件归档统一文件顺序、时间戳及 gzip 系统标识，避免构建主机信息改变摘要。本地项目可省略 `repository`。可通过 `--output DIRECTORY` 指定路径。初始化生成的 `npm run build` 使用 `--replace`，重复构建成功后替换上次的输出。直接运行 `ekdys-plugin build` 默认要求新目录。已有完整安装清单和 `plugin.js` 时，运行 `npx --no-install ekdys-plugin pack SOURCE OUTPUT` 生成本地目录、`ekdys-plugin.tar.gz` 和两项 SHA-256 摘要。

填写 GitHub 仓库 HTTPS 地址后，SDK 默认使用名称最后一段作为发布标识。需要自定义发布标识时，在地址末尾加上 `#release=自定义标识`，标识使用小写英文、数字和连字符。也可在初始化时传入 `--repository https://github.com/OWNER/REPO`。示例会生成 `dist/hello-v0.1.0/release/`。将其中的归档和 `checksums.json` 上传到 `plugin-hello-v0.1.0` Release，向用户提供标签页链接。

### 按需打包与动态调用

构建器从各端正式入口跟踪 npm 依赖，剔除未使用的导出并压缩 JS 和清单。安装包只包含 `plugin.json`、`plugin.js` 和可选的 `resources.bin`。源码、测试、预览入口、源码映射及开发依赖留在项目中。

- 通过 `import { resources } from "@ekdys/plugin-sdk"` 和 `resources.readText("labels.json")` 或 `resources.readBytes("icon.png")` 直接读取固定名称时，仅打包引用的文件和宿主图标 `logo.png`。动态文件名、反射、转交读取器、动态导入或转导出时保留该目标可用的全部资源。共享目录和目标目录只放可随包交付的文件。
- 压缩保留函数名、类名和属性名。按名称调用时，用 `const actions = { save, load }` 显式引用处理器，再通过 `actions[key]` 或 `Reflect.get(actions, key)` 查找。仅靠字符串拼接的局部变量名无法建立模块引用。带注册副作用的模块须从正式入口导入，确保其 npm `sideEffects` 声明与实际行为一致。

### 实时预览插件

安装支持插件预览的 Ekdys 桌面客户端后，在插件源码项目根目录运行 `npm run dev`。已有项目或已有其他 `dev` 脚本时可运行 `npx --no-install ekdys-plugin dev`。初始化和构建只需要 SDK 工具链。

macOS 通过系统登记的应用标识查找，Windows 使用安装器登记的位置，Linux 解析 `PATH` 中的 `Ekdys` 命令。SDK 根据桌面包声明的预览协议选择客户端。便携版或并存多份客户端时，可用 `EKDYS_CLIENT` 指定应用目录（macOS 为 `.app`）或可执行文件的绝对路径。

预览直接读取项目的 `package.json`、目标目录的 `plugin.json` 和 `plugin.ts` 或 `plugin.js`，无需先执行 `build`。即使已有 `dist`，预览也只跟踪当前源码和依赖。验收成品目录或压缩包时，请在客户端的插件管理中选择本地安装。

客户端预览要求 `src/client/plugin.json` 的 `contributions` 包含 `ui.navigation`。缺少入口时终端会显示清单位置、错误码 `preview_navigation_required` 和可添加的声明。双端插件默认打开 `src/client`。运行 `npm run dev -- --target server` 可预览 `src/server` 声明的 `ui.administration` 管理员设置。只有服务端源码时直接运行 `npm run dev`。管理员窗口使用正式设置组件，调用插件的 `admin` 入口。可用三个虚拟用户测试列表和行操作，或直接在设置页面编辑临时记录。保存源码时保留同一插件的记录和当前分区，重置或关窗时清空。预览期间请手动输入测试词条，文件导入仅在正式页面开放。

看到 `Preview ready` 后即可操作窗口。SDK 监听文件变更，合并连续保存，脚本、清单或资源的输出发生变化时自动重绘。重复保存相同内容会保留原画面。构建失败时查看终端提示，修复后保存即可恢复。关闭窗口或按 Ctrl+C 结束。

默认运行正式入口，直接使用插件自身的初始状态。普通插件和管理员设置可以省略预览数据。预览只使用本地临时状态，外部授权为空。

需要展示联网后的界面时，可编辑初始化生成的 `preview.ts` 或 `preview.js`。例如已有处理器 `handle` 从 `workspace.ts` 导出，且它的状态包含 `items`，则开发入口只需为首次绘制提供示例值。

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
