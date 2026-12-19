# TypeScript 插件与数据 SDK

SDK 提供插件清单、同步处理器、声明式控件、事件与记录协议的类型和校验函数，以及受控传输辅助接口。宿主独立核验输入、当前权限及结果，并负责插件准入、启停和执行。支持的入口、预算和验证范围以各接口的宿主契约为准。 [契约索引](../../docs/contracts/README.md)

标识符、记录修订和静态错误码共用严格全字符串校验，尾随换行不视为规范值。P2P字节转换在运行时提供标准Uint8Array十六进制方法时使用捕获的内置方法，较早的ES2022环境保留有界回退；两者执行相同格式校验，不调用输入对象自行覆写的方法。

`utf8Bytes` 计算 UTF-8 字节数，无需生成编码副本。需要拒绝不成对代理码元时先调用 `validUnicode`。单独计数时，不成对代理码元按 UTF-8 替换字符的三字节长度计入。

SDK无第三方运行时依赖。Node.js 24.22.2、TypeScript 7、Rolldown 1.3.1 和 rolldown-plugin-dts 0.30.1 仅用于开发／构建／验证；嵌入式插件不获得Node.js、DOM、文件、网络、数据库或进程API。`downloadRecord`、`uploadRecord`和`createPeerClient`在受信客户端环境使用AbortController、单调计时和计时器，并由调用方提供已认证传输；`createWorkerPeerClient`只消费隔离交互worker显式传入的单次原生桥，支持同一VM的async handle／await／继续，不提供Node、计时器或直接网络权限。`createEventClient`在构造时固定server或peer的一份受信绑定，严格验证原input与memory_accepted回执，失败不自动换路或重放。

## 在仓库中构建与测试

在仓库根目录执行：

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm --prefix sdk/ts test
npm --prefix sdk/ts run package -- --output .cache/plugin-sdk
```

仓库根目录的 `npm ci` 安装 npm 工作区依赖，`npm test` 执行 SDK 测试，`npm run build` 批量构建第一方插件。各插件从 `@ekdys/plugin-sdk` 导入类型和函数。

SDK 目录的 `build` 生成 SDK 制品。包根入口 `@ekdys/plugin-sdk` 由 `dist/ekdys-sdk.js`（ESM）和 `dist/ekdys-sdk.d.ts` 提供函数和类型。`package` 构建并生成可安装的 `.tgz`。`dist/ekdys-plugin.mjs` 集成初始化、预览、构建和归档命令。SDK 和插件构建都使用 Node.js。运行 `python3 -m scripts.checks.plugin_sdk .cache/plugin-sdk/*.tgz` 可在仓库外的临时项目中单独验收。 [开箱构建与导出](README.md#构建并导出插件)

`build:fixtures` 先构建 SDK，再用公开类型声明构建合成测试夹具。使用 SDK 运行时函数的夹具将依赖打成单文件，只向 worker 暴露 `globalThis.handle`。`typecheck` 构建 SDK 并检查夹具类型，省略夹具 JS 生成。 [测试夹具](../../tests/fixtures/plugins/README.md)

`test` 通过 `build:fixtures` 准备产物，随后由 `test:built` 在这批产物上运行 SDK 接口测试及夹具处理器回归。SDK 接口测试覆盖公开打包入口、共享清单／JSON／控件／事件视图样例、拒绝路径、UTF-8 限额、安全整数和嵌套深度。 [夹具回归](../../tests/fixtures/plugins/README.md)

公开 JSDoc 随 `ekdys-sdk.d.ts` 分发，说明适用入口、状态来源及授权边界，供编辑器显示。运行 JS 在打包时移除这些注释。

源码按职责维护：`index.ts`显式汇总公开接口与同步处理器类型，`manifest.ts`负责声明、依赖与权限范围校验，`json.ts`负责有界JSON文本解析和`ValidationError`，`validation.ts`集中UTF-8、Unicode、纯文本、精确字段与短标识校验。`widget.ts`、`event.ts`和`data.ts`单向复用基础校验，分别维护声明式控件、事件／持久发布和记录选择器协议；`media.ts`维护精确媒体记录选择，字节与授权始终由原Rust入口持有；`contribution.ts`负责有界订阅声明及同步处理器组合；`clipboard.ts`负责客户端文字剪贴板的请求构造与严格结果校验；`peer.ts`负责客户端单次P2P请求及原对端／用途绑定的结果校验；`record-download.ts`组合严格范围回执与顺序下载，`record-upload.ts`维护上传封套、严格回执与顺序上传，两者分别管理客户端取消／总期限。单一公开入口不合并这些源码职责，内部校验辅助函数不额外导出。

公开入口包括 `PluginManifest`、`PluginDependency`、`PermissionRequest`、`PluginHandler`、`PluginAction`、`JsonValue`、`parseManifest(text)` 和 `parseJsonValue(text)`。JSON 校验从有字节上限的文本开始，拒绝重复对象键（包括转义后相同的键）、非有限数、超出 JavaScript 安全整数范围的整数、深度大于 32 或无效 Unicode 标量；manifest 另拒绝未知字段与重复能力。原始 JSON 文本样例在 `tests/fixtures/json-text.json` 与 Rust 共用，避免测试重序列化时掩盖重复键或改变数值字面量。

各端 `plugin.json` 用 `formatVersion` 指定清单格式、`apiVersion` 指定宿主接口版本，当前均为 `1`。插件自身的三段数字版本来自 `package.json` 的 `version`。目标由 `server` 或 `client` 源码目录确定。SDK 将各端源码分别编译为 `plugin.js` 并写入安装清单的 `main`。打包已有目录时，`main` 也必须指向 `plugin.js`。`package.json` 的可选 `author` 提供展示用署名，SDK 只导出作者名称。客户端控件通过 `ui.navigation` 注册界面，返回视图时使用的 `host.echo` 由宿主内部授权。每份清单最多申请 8 种能力，逐项填写用途、范围和是否必需。SDK 导出 `CAPABILITIES` 和可用于设备操作的 `DEVICE_OPERATIONS`。直连、监听和剪贴板以外的设备操作必须设为可选。事件订阅和正文读取分别授权。跨应用请求限定到具体应用或其导出的单个操作。 [权限声明和范围](../../docs/contracts/host/plugin-host.md)

可选字段 `dependencies` 为至多8项的 `PluginDependency[]`，每项精确包含 `{name:string,version:string,required:boolean}`。`name` 使用与插件相同的命名规则，拒绝自依赖、重复ID、未知或缺失字段及非规范版本。字段缺省表示没有依赖，`parseManifest`的结果也省略该字段；显式空数组保持空数组。SDK只校验单份声明；依赖是否存在、就绪、版本相容及循环由Rust Host检查，声明不安装或启用提供者，也不授予能力。只读插件 API 使用 `host.app.invoke` 的精确 `api:<提供方ID>/<API名称>/1/<操作>` 范围。

### 调用其他插件的只读 API

提供方使用 `api.export` 声明字段，并声明 `host.app.handle` 和 `host.storage.read`。消费者声明提供方依赖和精确的 `host.app.invoke` 范围，实现 `PluginApiHandler<Input, Output>`。第一次运行返回 `{apiRequest:true}`，取得经 Host 校验的 `result` 后返回 `{value}`。两个阶段分别运行在独立 worker，配置、授权、请求选定和加密状态由受信端持有。

以下示例编码一次选定的只读操作。提供方清单为该操作声明文本字段 `id`，受信调用方把编码结果填入已授权账号通道的 `plugincall.value`。

```ts
import { createPluginApiRequest } from "@ekdys/plugin-sdk";

const value = createPluginApiRequest({
  consumer: "dev.example.reader",
  scope: "api:dev.example.records/metadata/1/title",
  input: { id: "sample" },
});
```

实际部署须选择并批准提供方和消费者包。请求使用消费者声明的完整操作范围和提供方声明的输入字段。字段含义、对象访问规则和结果由提供方的公开契约定义。 [插件 API 契约](../../docs/contracts/host/plugin-host.md#同宿主只读插件-api)

服务端应用的 `DataHandler` 可通过 `StorageAction` 选择当前用户的加密临时记录（`read_temporary`、`write_temporary`），分别申请 `host.record.read` 和 `host.record.write`。持久读写使用 `read` 和 `write`，分别申请 `host.storage.read` 和 `host.storage.write`。四项均为可选权限。使用账号控件时，临时记录的成功回执可用 `parseDataResult(input.accountResult.value)` 解析。修改已有记录时将回执的 `revision` 作为 `expected` 传回。正文、版本和结果格式见[数据调用契约](../../docs/contracts/host/storage.md#插件选择的公开数据调用)。

本地探针使用 `ekdys-cli run PACKAGE_DIR`。同时声明回显和状态查询时，用 `--action host.status` 选择查询。只声明状态查询的探针直接执行查询。处理器收到 `{"capability":"host.status"}` 后返回 `{ capability: "host.status", payload: null }`，宿主向终端返回这个插件自身的标识和状态。

普通worker入口为同步`globalThis.handle(input)`，返回形状由调用入口定义。本地action的`PluginAction`仅允许`host.echo`和`host.status`，示例返回`{ capability, payload }`；事件、持久发布和数据处理器使用各自声明类型，不能混用返回协议。宿主在调用和结果提交时独立检查票据及当前授权。普通同步入口拒绝Promise；显式P2P worker入口另允许一次有界exchange及同VM异步续算，见本文隔离异步说明与[worker契约](../../docs/contracts/host/worker.md#交互式客户端计算)。模块加载、npm包解析和任意宿主对象不在这些接口中；manifest依赖只用于宿主生命周期检查。

插件清单可用 `repository` 声明 HTTPS 源码仓库主页。通过 GitHub Releases 发布时，在仓库地址末尾加上 `#release=插件标识`，例如 `https://github.com/example/extensions#release=chat`。宿主使用稳定的插件标识定位后续版本。首次安装时，把已上传目标归档与校验清单的标签页链接 `https://github.com/example/extensions/releases/tag/plugin-chat-v1.0.0` 提供给用户，由宿主将实际下载来源记入安装收据。省略仓库字段的插件可以从本地或通用 HTTPS 制品地址安装。 [来源与更新规则](../../docs/contracts/host/package-sources.md#客户端插件更新)

## 媒体记录选择

server插件可用`MediaHandler`接收原`DataInput`，通过`createMediaPreview(record,revision,profile)`返回声明式选择；`parseMediaPreview(text)`严格解析同一格式。例：`createMediaPreview("media:synthetic","1","rgba")`。修订保持规范十进制字符串，profile仅`rgba`或`pcm`；字段、512B上限及错误码由[媒体契约](../../docs/contracts/host/media.md#插件选择与原engine预览)维护。

受信 Rust 消费者经宿主复核 `host.app.handle`、`host.storage.read` 和 `host.media.decode`，再读取所选记录并执行预览。SDK 传递选择描述，记录字节及其清理由 Rust 消费者持有。 [宿主媒体契约](../../docs/contracts/host/media.md#插件选择与原engine预览) · [合成选择器](../../tests/fixtures/plugins/media-ts/plugin.ts)

## 声明式控件

客户端插件在清单中声明 `{"type":"ui.navigation","label":"…"}` 即可注册一个导航入口。仅呈现界面时可使用 `"permissions":[]`。安装后，用户可打开入口查看启用状态；在管理页启用后宿主才调用插件处理器。账号访问、系统通知等能力按需单独声明。 [导航与窗口](../../docs/contracts/host/client-ui.md#管理页工作区与外壳贡献)

控件处理器接收当前状态和用户动作，返回供客户端渲染的视图。输入与快照均使用 `widgetVersion: 1`。 [控件协议](../../docs/contracts/host/widgets.md)

数据处理器可用 `MAX_DATA_VALUE_BYTES` 计算一般数据值的 UTF-8 预算。列表可用 `MAX_WIDGET_ITEMS` 和 `MAX_WIDGET_LIST_VIEW_BYTES` 按实际内容分页。含导航或非空列表的视图按紧凑 JSON 的 UTF-8 字节数计入预算，包括已选字段的翻译。

`@ekdys/plugin-sdk` 提供 `WidgetHandler`、`WidgetInput`、`WidgetSnapshot` 和 `WidgetView`。视图可声明一个 `WidgetTextInput`、有界 `WidgetListItem` 列表和 `WidgetAction` 按钮。文本提交在事件中包含 `action` 和 `value`。`parseWidgetSnapshot` 校验精确字段和预算，失败统一抛出静态 `WidgetValidationError`。原始样例在 `tests/fixtures/widgets.json`，由 Rust、TS 和 Flutter 共用。

用 `input.granted.includes("client.file.read")` 判断是否显示导入按钮。该列表反映本次输入时的插件授权，系统仍可能拒绝或取消操作。以下声明让用户选择一个最多 1024 字节的 TXT、CSV 或 JSON 文件。

```json
{"capability":"client.file.read","scope":"self","purpose":"导入用户选择的文本","required":false}
```

```ts
const action = { id: "import", label: "导入文本", device: "client.file.read" } as const;
```

在 `event.action === "import"` 时检查 `event.deviceResult`。成功时从 `text` 读取正文。取消或失败时保留当前内容。 [设备操作和结果](../../docs/contracts/host/widgets.md#前台设备按钮)

前台发起的 HTTPS 操作可通过按钮或输入框的 `https` 字段声明，清单需声明可选的 `client.https.request` 权限。请求描述随当前视图一起校验。受信客户端负责接收用户凭据，CLI 复核授权和接收目标。脚本只从事件取得有界结果。 [请求格式与限额](../../docs/contracts/host/widgets.md#受信-https-请求)

客户端插件可以在 `plugin.json` 声明 `{"capability":"client.notification.show","scope":"self","purpose":"显示系统提示","required":false}`，再在 `WidgetAction.device` 使用同一能力。用户同意并触发该动作后，由 CLI 复核授权，系统适配器显示通用提示。`event.deviceResult` 返回操作状态。独立于工作区的账号通知事件沿[账号型插件通知设计](../../docs/contracts/host/plugin-host.md#账号型插件通知设计)推进。

本地控件可以在同一个 `handle` 中支持重绘。首次调用时 `state` 和 `event` 都为 `null`。已有状态且 `event === null` 时，用当前状态重新绘制。只有收到动作时才更新状态。例如计数到 3 后重绘，仍显示 3。Rust 宿主持有修订、实例代次和动作票据，并在提交时复核授权。 [计数器示例](../../tests/fixtures/plugins/widget-ts/plugin.ts) · [客户端桥接](../../docs/contracts/host/client-ui.md)

`trayLabel` 声明当前插件的托盘入口，仅用于打开工作区。`statusItems` 声明最多四项状态，可包含标签、图标、计数及已声明的动作。`badge: {}` 显示圆点，`badge: { count: 3 }` 显示计数，省略 `badge` 或将计数设为零可清除角标。平台显示规则、字段预算及派发条件见[控件契约](../../docs/contracts/host/widgets.md)。

### 多语言

在目标目录的 `i18n/` 下按语言放入译文即可。`npm run dev` 和 `npm run build` 会发现语言和分组，为 TypeScript 入口自动生成 `i18n/messages.d.ts`。运行时的 `messages.js` 由工具直接编入目标包。客户端和服务端各自只包含自己的译文。

例如在 `src/client/i18n/en/workspace.json` 放入英文文案。

```json
{"title":"Tasks","count":"{count:int} tasks","owner":"Assigned to {name}"}
```

在 `src/client/i18n/zh/workspace.json` 放入对应的中文译文。

```json
{"title":"任务","count":"{count:int} 项任务","owner":"负责人为 {name}"}
```

```ts
import { localizeWidget } from "@ekdys/plugin-sdk";
import { i18n } from "./i18n/messages.js";

const messages = i18n.select("zh-Hant-TW");
const detail = messages.count({ count: 3 });
const view = localizeWidget(i18n, text => ({
  text: text("text", m => m.owner({ name: "Ada" })),
  page: { type: "form", title: text("page.title", "title") },
  actions: [text.action("open", "title", "inbox")],
}));
```

- 为已有语言添加分组时使用相同的小写文件名，可含数字和连字符。每个分组的键在目标内唯一。参数 `{name}` 接受字符串，`{count:int}` 接受安全整数，参数可以换序和重复。`{{code}}` 原样显示。工具会指出缺失或错误的文件和词条。
- 含导航入口时，静态的 `title` 会自动填入导航清单。默认文案用 `i18n.base`，在选择特定语言或提供控件覆盖时才构造相应的语言表。
- `localizeWidget` 只构建一次页面。用 `text(显示字段, 静态键或文案函数)` 标记需要翻译的内容，SDK 自动生成默认文本和有差异的译文。字段名使用 `text`、`trayLabel`、`navigationLabel`、`navigationEmptyText` 或[控件标签键](../../docs/contracts/host/widgets.md)。编辑器会提示支持的字段和可选静态键。带参数的文案需要传入函数，参数名和类型都由翻译源生成。文案函数只格式化内容。请求、分页、用户输入和权限都留在外层。
- `text.action(id, 文案, 可选图标)`、`text.entry(id, 文案)` 和 `text.item(id, 文案)` 可以直接创建动作、导航项和列表项。字段名由 ID 自动生成。多处复用同一个字段时使用同一键或同一文案函数，避免相互覆盖。
- 撤回提示会显示显式指定的 `item.<id>.sender`。SDK 自动为默认语言保留这个标签，即使各语言译文相同。需要自定义显示覆盖时可直接使用 `i18n.overrides`。
- 单一语言自动成为默认语言，多种语言时优先使用 `en`。要指定其他默认语言或多种语言均非英文，在 `i18n/manifest.json` 写入 `{"defaultLocale":"fr"}`。优先匹配完整标识，再依次尝试书写系统、地区和基础语言。示例 `zh-Hant-TW` 可匹配 `zh-Hant`、`zh-TW`、`zh`，没有可用译文时显示目标的默认文案。

### 候选选择

表单的 `dialog.picker` 使用 `{ filterLabel, selectionLabel, selected }`。把已有的导航候选 ID 按选择顺序放入 `selected`，让 `navigation.selected` 保持 `null`，省去 `view.items` 的副本。客户端会标出已选候选，使用当前语言的标题并保留筛选框。把“加载更多”声明为普通动作，即使筛选后没有候选也能继续翻页。

### 附件分片

`attachmentPartCount` 计算给定字节数的分片件数，`isAttachmentPart` 按给定对象大小和序号核对规范 Base64，`parseAttachmentPage` 校验同一暂存代次内的一条分段记录。插件持有业务对象选择和策略。存储、执行授权和修订复核由宿主处理。 [附件控件](../../docs/contracts/host/widgets.md#附件交互)

## 受控记录与完整下载

`@ekdys/plugin-sdk`提供`DataHandler`／`StorageAction`类型、`createDataRequest`、`parseStorageAction`、`parseDataResult`和共享严格解析器`parseRecordRangeResult`。普通读写适合有界文本，二进制记录通过固定修订的范围读取；格式、字段与预算以[存储契约](../../docs/contracts/host/storage.md#固定修订的分段读取)为唯一来源。处理器选择记录，客户端只提交动作元数据，数据回执不确认应用state／view、广播或普通事件持久化。

`downloadRecord(exchange,{signal?,timeoutMs?})`的exchange接收`{operation:"read_range",expected,offset,length}`和本次AbortSignal，返回发送前独立保留的`id`及原始`receipt`。整个下载绑定同一认证主体与socket，断连、过期或连接替换必须拒绝当前操作，不能在回调中换连接继续拼接，也不能从收到的回执学习期待ID。请求号与普通input／data／event共用当前连接分配器；每片独立期待的ID必须严格递增，允许其他请求造成间隔，SDK拒绝重复、倒退或耗尽后回绕。SDK不创建第二份权威计数器。

```ts
import { createDataRequest, downloadRecord } from "@ekdys/plugin-sdk";

// connection已绑定同一主体、socket和当前合法快照；以下方法由受信传输适配提供。
const record = await downloadRecord(async (range, signal) => {
  connection.assertCurrent();
  const id = connection.allocateRequestId(); // 在发送前保留期待，不能从回执取值。
  const snapshot = connection.currentSnapshot();
  const request = createDataRequest({
    id, revision: snapshot.revision, inputRevision: snapshot.inputRevision,
    action: "record", value: JSON.stringify(range),
  });
  const receipt = await connection.exchange(request, id, signal);
  connection.assertCurrent();
  return { id, receipt };
}, { signal });
```

该示例仅展示传输回调职责，`connection`不是SDK提供的全局对象；适配器仍须停止取消后的I/O并回收自己的资源。辅助函数顺序读取最多八段，核对请求号、固定revision、总长、连续offset及精确片长，完整成功后返回`{revision,value:Uint8Array}`；缺失为`{revision:null,value:null}`，已有空记录保留正修订及空数组。取消、总期限、拒绝、错序、截断或修订变化不会交付部分结果，也不自动重试；SDK清零自身失败缓冲，成功数组转交调用方，JS字符串和外部副本不保证擦除。SDK总期限与每片服务端请求期限分别承担各自职责，不是服务器父任务或跨段原子授权。

管理员的 `describe` 请求只携带当前 `locale`。处理函数用 `i18n.select(locale)` 生成这一种语言的控件文案，直接返回 `{ dataVersion: 1, description: view }`（`ManagementDescription`）。描述不选择记录或目录，不返回写入内容。各语言保持相同的操作标识，切换语言时宿主可沿用当前页和搜索内容。

数据库codec由可信Rust管理，公开SDK不选择压缩或取得SQL接口；读取回执始终描述还原后的原始正文，base64仅为二进制文本传输编码。实现与真实worker／WSS／SQLCipher验证状态见[进度](../../docs/development/progress.md)，不能用SDK逻辑测试代替完整消费者或平台验收。

## 受控分段上传

`@ekdys/plugin-sdk`导出`uploadRecord(exchange,bytes,{signal?,timeoutMs?})`，以及独立的`createRecordUploadBeginRequest`、`createRecordUploadAppendRequest`、`createRecordUploadCancelRequest`和`parseRecordUploadResult`。输入限`Uint8Array`且最多65536字节；SDK持有一份不可变快照，顺序发送一次begin和最多16次append，每片原始字节最多4096，base64使用规范padding。空记录也必须发送begin和唯一的空append。成功只返回`{uploadId,recordRevision}`，不确认应用state／view、广播或其他事务。

exchange接收`{operation:"begin",totalBytes}`或`{operation:"append",uploadId,offset,value}`以及AbortSignal，返回发送前独立保留的`id`和原始`receipt`。begin的动作、短业务value及两种视图修订由绑定传输提供；短value须使业务处理器选择同一个totalBytes。只有处理器返回的`StorageAction`可以选择record和expected；上传正文由Rust收集并提交，不经过worker。SDK只核对客户端传输顺序和回执，首末选择器、授权、父期限、连接归属、加密和原子CAS均由Rust执行。

```ts
import {
  createRecordUploadBeginRequest, createRecordUploadAppendRequest, uploadRecord,
} from "@ekdys/plugin-sdk";

const uploaded = await uploadRecord(async (request, signal) => {
  connection.assertCurrent();
  const id = connection.allocateRequestId();
  let wire: string;
  if (request.operation === "begin") {
    // 由调用方提供操作元数据，使处理器选择本次totalBytes和预期记录修订。
    const metadata = connection.uploadMetadata(request.totalBytes);
    wire = createRecordUploadBeginRequest(
      id, metadata.revision, metadata.inputRevision, metadata.action, metadata.value,
    );
  } else {
    wire = createRecordUploadAppendRequest(id, request.uploadId, request.offset, request.value);
  }
  const receipt = await connection.exchange(wire, id, signal);
  connection.assertCurrent();
  return { id, receipt };
}, bytes, { signal });
```

这里的connection和uploadMetadata仍由受信传输适配器提供，SDK不创建socket、授权或第二份请求号分配器。整个上传须绑定同一认证主体与socket；不允许断线重连后继续append。SDK核对每次独立期待ID、begin对应uploadId、连续nextOffset、totalBytes、状态与规范recordRevision，并拒绝多余字段、重复字段、重复ID和错误回执。

客户端总期限默认1000ms，可配置1–1000ms，只能收紧服务端自begin入站起的1秒父期限。外部取消与总期限均能停止等待不配合的传输，迟到回执不再解析，失败不返回部分成功。SDK在所有结果下清零自身唯一字节快照，不修改调用方原数组；JS字符串和外部副本不保证擦除。失败不自动retry、cancel或改用另一连接。

`RecordUploadError.code`区分无效调用、取消、超时、传输失败、明确拒绝和`record_upload_unknown`，`detailCode`仅提供静态原因，已关联时保留uploadId。最终append交给传输后，若丢失完整commit回执，包括超时、取消、断连或非法回执，结果必须按unknown处理；服务端两种`storage_commit_unknown`也保持unknown。调用方须显式读回并用修订/CAS对账，不能据本地取消认定未写入。独立cancel封套只用于调用方主动取消未完成候选，也不能撤销或否认已经发生的提交。完整协议见[存储契约](../../docs/contracts/host/storage.md)，SDK夹具不替代SDK到真实WSS的完整端到端验收。

## 第一方事件服务

`@ekdys/plugin-sdk` 导出 `AppHandler`、`ExtensionHandler`、`ExtensionEvent`、`ExtensionInvocation`、`EventView` 和 `parseEventView`。应用处理器返回下一状态、视图及事件，扩展处理器返回一次调用意图或 `null`。事件订阅、读取和调用针对精确的 `app:<id>/main` 范围各自授权。 [事件契约](../../docs/contracts/host/events.md)

扩展通过可选manifest字段 `contributions` 明确声明订阅，最多8项，每项精确包含 `{type:"event.subscription",id,topic}`。`id`与`topic`均为1–32字符、以小写字母开头的短标识，后续只允许小写字母、数字或连字符；分别拒绝重复ID和重复topic，未声明或空数组均不订阅，也不表示通配。非空订阅要求同时声明同一精确应用范围的 `host.event.subscribe`、`host.event.read` 和 `host.app.invoke`；声明不产生grant。

```json
"contributions": [
  { "type": "event.subscription", "id": "refresh-record", "topic": "record-updated" }
]
```

`createExtensionHandler`组合多个显式处理器，并为到达的事件选择唯一匹配topic；没有匹配时返回 `invocation:null`。处理器只返回同步调用意图或null，注册冲突立即拒绝，回调异常保持失败。辅助函数持有本次VM内的固定处理器映射，不向宿主注册服务，不保存跨调用状态。

```ts
import { createExtensionHandler, type ExtensionHandler } from "@ekdys/plugin-sdk";

declare global { var handle: ExtensionHandler; }

globalThis.handle = createExtensionHandler([
  {
    id: "refresh-record",
    topic: "record-updated",
    handle: () => ({ action: "refresh", value: "sample" }),
  },
]);
```

插件manifest须列出实际订阅；本地处理器表不会扩大声明范围。Rust Host独占注册表、实例生命周期和代次管理，在交付前按已批准范围与topic过滤，最终调用仍复核当前授权、期限和修订。每次worker调用继续使用独立进程和新VM；组合接口不增加常驻worker、任意宿主对象、异步处理器、通配订阅或新的环境权限。

`EventView.inputBinding` 接受 `"view"` 或 `"declaration"`。`"view"` 适用于依赖完整视图的动作，要求当前视图修订匹配。`"declaration"` 适用于和展示列表独立的输入，在输入声明修订未变时允许较旧的视图修订。两种模式都由处理器基于当前 `state` 检查动作前提。

事件服务的 WSS 封套使用 `version: 1`。宿主快照提供 `revision` 和 `inputRevision`，输入携带从合法快照观察到的两个值。展示文本或列表更新只推进视图修订。输入声明、绑定模式或实例发生变化时推进输入声明修订。修订用于检查输入前提，授权仍由宿主复核。

协议、状态、权限和公开视图增量见 [事件契约](../../docs/contracts/host/events.md)，运行/真实浏览器验证见 [事件记录](../../docs/development/m1/events.md)。类型与解析成功不构成批准、执行资格、Node/npm 兼容或正式 SDK 冻结。

扩展返回非空 `invocation` 时，宿主核对事件入队时保存的输入前提。`"view"` 要求视图和输入声明修订都匹配，`"declaration"` 要求输入声明修订匹配。前提过期返回 `stale_revision`，由调用方按业务契约处理。`invocation: null` 表示本次无需调用，仍须通过当前授权检查。

## 客户端文字剪贴板

声明`client.clipboard.read`／`client.clipboard.write`时通常使用`required:false`；用户主动粘贴／复制时再向受信CLI申请，安装或启用不自动申请／批准。`createClipboardRead(maxBytes?)`和`createClipboardWrite(text)`创建严格请求；`parseClipboardRequest`／`parseClipboardResult(text, originalRequest)`核验边界，抛出静态`ClipboardValidationError`。单次上限8192 UTF-8字节，可收紧读取上限，允许换行及有效Unicode，不提供HTML／URI转换、监听或历史。

```ts
import { createClipboardRead, createClipboardWrite, parseClipboardResult } from "@ekdys/plugin-sdk";
const paste = createClipboardRead(4096);
const copy = createClipboardWrite("用户选中的文字");
// 由可信客户端传输提交请求；SDK不创建全局OS对象或授予权限。
// const result = parseClipboardResult(await transport(paste), paste);
```

请求不含pluginId或批准标记，CLI从当前执行上下文绑定原插件、Host票据、取消和绝对期限。写入派发后的失败／超时可能已改变系统剪贴板，不能自动重试。macOS原生适配与Android原生适配的实际资格、尚未装配的Android桥接及GUI交互分别见[契约](../../docs/contracts/host/clipboard.md)和[进度](../../docs/development/progress.md)。其他设备能力通过前台设备按钮协议使用，随平台适配提供。 [设备按钮契约](../../docs/contracts/host/widgets.md#前台设备按钮)

应用装配可调用`createClipboardClient(trustedExchange)`绑定一次受信传输，插件使用`await clipboard.getClipboardData({maxBytes:4096,signal})`与`await clipboard.setClipboardData(text,{signal})`。每次只发送一个功能请求，缺权限的按需申请／系统批准及执行由CLI传输owner统一处理，拒绝抛出静态`ClipboardError`。受信传输需要交互而无法提供时应返回`interaction_required`，当前无交互Rust入口缺grant返回`permission_denied`；写入结果未知返回`clipboard_write_unknown`，不自动重试、缓存授权或轮询剪贴板。当前尚未提供全局客户端transport或图形申请；Rust受信按需入口已支持原请求的待批准／仅本次执行，非交互入口缺grant明确拒绝；这些接口不等于完整安装端权限弹窗。

受信CLI可用`PendingGroup`把同一插件的两个原剪贴板申请合并展示，分别选择允许／拒绝；仅允许项返回本次执行对象。SDK的单次功能调用与现有消息格式保持一致，不提供批准接口或默认批量授权。当前组合属于Rust装配入口，图形申请及面向插件的组合传输仍待安装端交付，见[多项同意契约](../../docs/contracts/host/clipboard.md#多项同意与逐项选择)。

## 插件P2P单次交换

主要面向需要直接交换获准数据的客户端插件。`createPeerClient(trustedExchange).exchange({mode, peerSha256, scope, data, signal?, timeoutMs?})`将申请和执行组合为一次调用；`mode`为`connect`或`listen`，分别声明可选`client.peer.connect`／`client.peer.listen`。`peerSha256`为独立可信来源确认的对端叶证书摘要，`scope`为双方确认的规范用途标签；标签不是插件身份。二进制`data`最多16384B，支持空数据；JSON边界采用小写hex，不是压缩。

```ts
import { createPeerClient } from "@ekdys/plugin-sdk";
const peers = createPeerClient(trustedExchange); // 受信CLI装配提供，插件不能用它自授权限
const received = await peers.exchange({
  mode: "connect", peerSha256: selectedPeerSha256, scope: "dev.example.exchange",
  data: new Uint8Array([0, 128, 255]), signal,
});
```

每次由CLI展示真实插件、对端、用途、所选端点／验证名称、CRL及实际正文摘要和字节数并请求批准；已持有普通grant不能跳过。插件不能传入插件选择器、地址、私钥、证书、裸socket或批准字段。CLI在worker执行前固定匹配的受信地址、验证名称、模式、配对材料及签名CRL，原上下文随申请／批准对象移交，执行不再接收可替换的连接配置；双端按整链检查撤销并拒绝过期／未知状态，再复核原Host票据，连接完成不授予文件或设备权限。SDK解析严格形状、预算和原peer／mode／scope，不接受远端重定向或授予。

已解码对象使用`validatePeerRequest(input)`取得五个自有数据字段的校验快照，拒绝accessor而不执行getter，随后修改原对象不会改变该快照；该入口避免对象再编码为文本、重新解析和扫描。需要二进制正文时，`decodePeerRequest(input)`校验同一对象并返回含独占 Uint8Array 的调用参数，原生转换与 ES2022 回退共用 SDK 实现。原始文本必须使用`parsePeerRequest(text)`，继续检查长度、Unicode、重复字段及同一语义约束。两入口只验证请求，不提供授权或真实插件身份，Rust宿主仍独立严格复核。

客户端按原signal和单调总期限停止等待，timeoutMs只允许1–15000ms收紧；派发后取消／到期保留unknown，迟到结果不交付。受信装配仍须显式关闭并核对资源终态。响应只接受自有数据字段，不调用getter。`PeerError.code`使用静态拒绝码；交付后超时、取消、传输或非法结果保留`peer_exchange_unknown`，不自动重试。成功仅为完整字节交换，不证明对端业务提交。`createPeerRequest`、`validatePeerRequest`、`parsePeerRequest`与`parsePeerResult`可供窄装配复用。已准入客户端包可在真实独立worker中使用同步请求helper，由Rust核对模式／原对端／标签并批准实际正文；CLI可从独立选定的本地加密配对记录提供同一个受信连接上下文，关闭／更新／撤销及来源变化废止原调用；设备模式还核对独立公钥签名的精确TLS证书及证书修订，同记录更新拒绝换设备／降级／回退；插件不取得记录根、路径、设备签名私钥或配对管理接口。可选[受信Node装配](../../apps/ekdys-cli/bindings/README.md)已将此异步调用接入真实CLI、原Host及TLS，也支持同一加密配对记录及独立device期待值，批准前核对公钥／证书修订；它不加载插件或代表正式安装运行时，不改变worker同步处理器限制；身份、资源与网络资格见[P2P契约](../../docs/contracts/host/peer-connections.md)。


当前同步worker可复用请求helper，例如合成`peer-ts`：

```ts
import { validatePeerRequest, type PeerRequest } from "@ekdys/plugin-sdk";
declare global { var handle: (input: unknown) => PeerRequest; }
globalThis.handle = input => validatePeerRequest(input);
```

构建须将helper打包为单文件script；实际准入只接受已审查的精确manifest／JS字节。该处理器仅产生请求，不能自行指定插件身份、地址、信任材料或批准。CLI在worker回收后经原Host请求同意，私密控制器核对实际正文SHA-256、包摘要、对端与用途、原地址／验证名称及CRL摘要才批准。具体命令及字节4／5的本地协议唯一维护在[P2P契约](../../docs/contracts/host/peer-connections.md)，不要求插件维护另一套申请或传输实现。
