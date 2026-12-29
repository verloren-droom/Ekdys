# TypeScript 和 JavaScript 插件指南

[第一个插件](README.md#在插件项目中使用) · [多语言](#多语言) · [宿主契约](../../docs/contracts/README.md)

从 `@ekdys/plugin-sdk` 按需导入能力。构建器把使用到的代码编入目标的 `plugin.js`。插件在独立环境里运行，系统操作和授权由宿主处理。

## 声明式控件

在 `src/client/plugin.ts` 中用 `widgets.register` 注册一个同步处理器。返回状态和视图即可，SDK 会填入协议版本并封装结果。首次打开时 `state` 和 `event` 都是 `null`。重绘时会带回上次保存的状态，此时 `event` 为 `null`。

```ts
import { widgets } from "@ekdys/plugin-sdk";

widgets.register(({ state, event }) => {
  const name = event?.value ?? (typeof state === "string" ? state : "");
  return {
    state: name,
    view: {
      text: name || "请输入名字",
      input: { id: "name", label: "名字", maxBytes: 64 },
      actions: [],
    },
  };
});
```

- 在 `plugin.json` 用 `ui.navigation` 声明导航入口。只显示界面时可以保留空权限列表。
- 用 `input.granted.includes("client.file.read")` 判断是否展示导入按钮。将 `device` 指向该能力，从 `event.deviceResult` 读取操作结果。取消或失败时保留原状态。
- `trayLabel` 用于打开工作区，`statusItems` 展示状态和动作，`badge` 显示角标。用 `syncAction` 声明同步动作，调度交给客户端。
- 桌面托盘同步需要单独声明可选权限 `client.background.run`。显示系统通知需要 `client.notification.show`。两者都使用 `self` 范围，分别授权，默认关闭。

控件可返回 `{ actionRejected: true }` 拒绝无效动作。账号请求和附件回执见[控件协议](../../docs/contracts/host/widgets.md)。用 `widgets.parseSnapshot(text)` 校验完整快照。

### 多语言

把译文放入对应目标的 `i18n/<语言标签>/<分组>.json`。预览和构建会检查所有语言的键与参数，生成 `i18n/messages.d.ts` 并自动编入该目标使用的文案。

`src/client/i18n/en/workspace.json`

```json
{"title":"Tasks","count":"{count:int} tasks","owner":"Assigned to {name}"}
```

`src/client/i18n/zh/workspace.json`

```json
{"title":"任务","count":"{count:int} 项任务","owner":"负责人为 {name}"}
```

```ts
import { widgets } from "@ekdys/plugin-sdk";
import { i18n } from "./i18n/messages.js";

const view = widgets.localize(i18n, text => ({
  text: text("text", m => m.count({ count: 3 })),
  page: { type: "form", title: text("page.title", "title") },
  actions: [text.action("open", "title", "inbox")],
}));
```

`widgets.localize` 只构建一次视图，再按标记生成有差异的译文。静态文案直接传键，带参数时传入格式化函数。`text.action`、`text.item` 和 `text.entry` 根据 ID 生成字段名。每个分组使用相同的小写文件名，键在同一目标内唯一。`{name}` 接受字符串，`{count:int}` 接受安全整数，`{{code}}` 原样显示。

导航入口会采用静态 `title`。单一语言自动成为默认语言，多种语言时优先使用 `en`。要指定默认语言，可在 `i18n/manifest.json` 写入 `{"defaultLocale":"fr"}`。`i18n.select("zh-Hant-TW")` 依次尝试完整标签、`zh-Hant`、`zh-TW`、`zh` 和默认语言。自有字典可使用 `locales.match(tag, dictionary)`，未匹配时返回 `undefined`。

## 资源与附件

共享文件放在 `resources/`，各端专用文件放在 `src/client/resources/` 或 `src/server/resources/`。同一目标内的文件名必须唯一，文件不能为空。

```ts
import { resources } from "@ekdys/plugin-sdk";

const title = resources.load("title.txt", { type: "text" });
const icon = resources.load("icon.png");
const bytes = resources.size("model.bin");
const header = bytes == null ? null : resources.load("model.bin", { length: Math.min(64, bytes) });
```

`load` 默认返回独立的 `Uint8Array`。`offset` 和 `length` 按字节计算，省略时从开头或读到末尾。缺失文件返回 `null`，非法范围和无效 UTF-8 文本会报错。按需读取大文件，宿主负责跨包读取与校验。默认每包 8 MiB，可用 `--pack-size-mib` 调整。

构建器保留静态引用的文件和 `logo.png`。动态文件名、反射或转交读取器会保留可能访问的全部文件。脚本及其代码依赖合计不超过 1 MiB。

### 播放随包音视频

将 `intro.mp4` 放在 `src/client/resources/`，在普通控件中声明播放器。

```ts
import { media, widgets } from "@ekdys/plugin-sdk";

widgets.register(({ state }) => ({
  state,
  view: { text: "使用演示", media: media.player("intro.mp4"), actions: [] },
}));
```

`media.player` 只接收小写的 `.mp4` 或 `.m4a` 资源名。用户点击播放后，客户端按需读取。无需传入文件内容、路径或网址。播放器不能与 `layout: "conversation"`、`page` 或 `dialog` 同时使用。

### 会话附件

把 `...attachments.item({ bytes, sha256, name })` 展开到会话消息里，文件名可省略。存储槽位和传输进度保留在插件状态里。

附件使用 `attachments.partCount(bytes)` 计算片数，`attachments.isPart(data, { bytes, part })` 校验单片，`attachments.splitPage` 拆分页。处理暂存数据时用 `attachments.parsePage(text, { bytes, part, generation })` 排除过期代次。拆页、解析和校验默认每页 8 片，暂存记录每页 4 片时传入 `pageParts: 4`。[附件交互](../../docs/contracts/host/widgets.md#附件交互)

## 服务端与扩展

每个入口注册一次。普通应用或需要处理多种输入的服务端使用 `plugins.register(handler)`，按 [应用事件](../../docs/contracts/host/events.md) 和 [存储契约](../../docs/contracts/host/storage.md) 返回对应结果。处理器的局部变量只在本次调用中有效。

事件扩展在清单中声明订阅、依赖和所需权限，然后一次注册一个或多个处理器。返回 `null` 表示无需响应。

```ts
import { events } from "@ekdys/plugin-sdk";

events.register({
  id: "acknowledge-message",
  topic: "message",
  handle: () => ({ action: "send", value: "已收到" }),
});
```

### 调用其他插件的只读 API

提供方在 `api.export` 声明操作及字段。消费者声明依赖和精确的 `host.app.invoke` 范围，用 `plugins.request` 编码所选操作。

```ts
import { plugins } from "@ekdys/plugin-sdk";

const value = plugins.request({
  consumer: "dev.example.reader",
  scope: "api:dev.example.catalog/metadata/1/title",
  input: { id: "sample" },
});
```

在受信账号通道中将 `value` 交给 `plugincall`。`PluginApiHandler` 首次返回 `{ apiRequest: true }`，取得经宿主校验的 `result` 后返回 `{ value: result }`。[插件 API 契约](../../docs/contracts/host/plugin-host.md#同宿主只读插件-api)

### 请求与传输

| 场景 | 常用方法 |
| --- | --- |
| 读取清单和 JSON | `plugins.parseManifest(text)`、`parseJsonValue(text)` |
| 存储操作 | `storage.request({ id, revision, inputRevision, action, value })`、`storage.parseResult(text)` |
| 二进制记录 | `storage.download(exchange, options)`、`storage.upload(exchange, bytes, options)` |
| 持久事件 | `events.request({ operation: "publish", key, ...input })`、`events.request({ operation: "lookup", id, key })`、`events.parseResult(text)` |
| 应用输入 | `events.bind(route, transports).input(input)`，路由为 `server` 或 `peer` |
| 媒体预览 | `media.preview({ record, revision, profile: "pcm" })`，修订为十进制字符串，画面用 `"rgba"` |
| 文字剪贴板 | `const client = clipboard.bind(exchange)`，再调用 `client.read()` 或 `client.write(text)` |
| 对等通信 | `peers.bind(exchange).exchange(options)` 可指定 `signal` 和 `timeoutMs`。隔离进程中使用 `peers.bindWorker(exchange)`，由宿主控制取消和超时，省略这两项。 |

`request` 只构造请求。`bind` 接收受信客户端提供的通道。普通插件无法直接访问系统剪贴板、文件、网络或进程。密码、密钥和用户授权由宿主持有。

记录传输可省略 `options`，或传入 `{ signal, timeoutMs }`。每次传输固定主体和连接。通道在发送前分配请求号，返回 `{ id, receipt }`。SDK 顺序分片，核对每片回执。成功下载的字节归调用方，传输通道由创建者关闭。结果未知时先按修订或原事件键核对，避免重复提交。

[记录读写](../../docs/contracts/host/storage.md) · [媒体预览](../../docs/contracts/host/media.md) · [剪贴板](../../docs/contracts/host/clipboard.md) · [对等连接](../../docs/contracts/host/peer-connections.md)

记录上传和下载的传输异常可在本地通过 `error.cause` 追踪。原异常可能含私有内容，分享日志前请脱敏。

## 开发与发布

### 检查与调试

`npm run check` 检查正式和预览入口、依赖、清单、译文及所选资源的元数据。可用 `-- --target client` 或 `-- --target server` 限定目标。检查不会执行插件或读取大资源的内容。开发时 `dev` 和 `build` 自动检查各自使用的入口。

SDK 使用随包安装的 TypeScript 检查 TS 和 JS，沿用项目的 `tsconfig.json`。终端会显示诊断位置、工具错误栈和失败原因。预览报错后，修复并保存即可继续。取消、超时和资源释放需要用运行测试验证。

### 预览数据

运行 `npm run dev` 预览客户端，或用 `npm run dev -- --target server` 预览声明了 `ui.administration` 的服务端管理界面。便携版可将 `EKDYS_CLIENT` 设为应用目录或可执行文件的绝对路径。

默认预览加载正式入口。需要示例数据时，可在 `preview.ts` 单独注册处理器。例如 `workspace.ts` 导出未注册的 `render` 函数时，可以这样指定初始状态。

```ts
import { widgets } from "@ekdys/plugin-sdk";
import { render } from "./workspace.js";

widgets.register(input => render({ ...input, state: input.state ?? { items: ["示例"] } }));
```

保存后窗口自动刷新，状态结构变化时可以重置。预览入口不进入正式包。安装插件后再验证实际授权和系统交互。

### 导出与发布

`npm run build` 成功后替换上次构建结果。直接调用 `ekdys-plugin build` 默认要求新目录，可用 `--output DIRECTORY` 指定位置。已有安装目录可用 `ekdys-plugin pack SOURCE OUTPUT` 归档。

大资源分包、预览传输和归档会在标准错误流显示字节进度。`pack` 校验已有脚本语法和包内容，将校验结果单独写入标准输出。

发布到 GitHub 时，在 `package.json` 设置仓库的 HTTPS 地址。发布标识默认为插件名称最后一段，可在地址末尾加 `#release=标识` 覆盖。将 `release/` 下的归档和 `checksums.json` 上传至 `plugin-<标识>-v<版本>` 对应的 Release，向用户提供标签页链接。[来源和更新](../../docs/contracts/host/package-sources.md#客户端插件更新)

## 在仓库中构建与测试

使用 Node.js 24.22.2，在仓库根目录运行以下命令。

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm --prefix sdk/ts test
npm --prefix sdk/ts run package -- --output .cache/plugin-sdk
python3 -m scripts.checks.plugin_sdk .cache/plugin-sdk/*.tgz
```

最后一步会在独立项目中验证安装、类型、双端构建和预览。
