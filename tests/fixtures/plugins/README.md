# 合成插件测试夹具

本目录是验证宿主与公共SDK的第一方合成夹具，覆盖本地探针、合成聊天／自动回复、受控加密存储调用、媒体记录选择及客户端P2P请求；不交付正式业务插件，也不授予真实设备或数据权限。

`build.mjs`仅构建本目录的TS测试插件；从仓库根目录运行`npm --prefix sdk/ts run build:fixtures`可先构建公开SDK再准备全部插件产物。SDK的普通`build`只生成SDK自身产物，完整`npm --prefix sdk/ts test`会自动准备夹具。

聊天／自动回复源码头部注明其服务端入口、构建和适用场景；SDK处理器类型和组合函数的JSDoc补充状态、调用建议与授权边界。注释中的示例不是授权或可跳过准入的运行入口；普通注释若进入生成JS，也必须按实际字节重新审查包摘要。

自动同意的 `fixture` 和 `widget-fixture` 命令校验命令对应的合成包角色和完整摘要。生产安装使用[包契约](../../../docs/contracts/host/package-admission.md)的格式、摘要和运行授权流程。

| 示例 | 开发入口 | 提交给本地探针运行器的入口 |
| --- | --- | --- |
| JavaScript | [probe-js/plugin.js](probe-js/plugin.js) | 同一文件 |
| TypeScript | [probe-ts/plugin.ts](probe-ts/plugin.ts) | 运行 `build:fixtures` 后产生的 `probe-ts/plugin.js` |
| 声明式组件 JavaScript | [widget-js/plugin.js](widget-js/plugin.js) | 同一文件 |
| 声明式组件 TypeScript | [widget-ts/plugin.ts](widget-ts/plugin.ts) | 运行 `build:fixtures` 后产生的 `widget-ts/plugin.js` |

probe-js/ts 的 manifest 使用不同插件 ID，并声明必需的 `host.echo` 与可选的 `host.status`，范围均为 `self`。安装声明不代表能力已获准，是否启用、是否批准调用以及何时撤销均由宿主检查。

处理器接收 JSON 并返回 `{ capability: "host.echo", payload: input }`。TS 通过类型表达式引用 SDK，无运行时 import/export；构建产物是可由嵌入式 JS 引擎加载的单文件 script。

widget-js/ts 是同一个合成计数器的两种实现，manifest ID 同为 `dev.ekdys.widget`，只声明必需的 `host.echo/self`，用于分别装载比较，不能同时安装为两个实例。输入 `{"widgetVersion":1,"state":null,"event":null,"granted":[]}` 初始化计数为 0，后续以宿主提供的状态及 `increment`/`reset` 动作产生下一状态和纯文本视图。状态与视图仍通过 `host.echo` payload 返回，授权、修订、过期动作及实例失效由宿主复核，不把探针中的 counter 模型加入核心。

组件契约与拒绝边界见 [声明式组件](../../../docs/contracts/host/widgets.md)。这只验证领域状态与渲染数据的分离，没有实际原生/Web UI、DOM、网络、持久化或客户端分发能力。

构建及SDK验证方式见[SDK说明](../../../sdk/ts/README.md)。合成输入不含真实用户数据；storage-js的本机旅程使用真实加密持久化，但不构成正式业务存储或平台资格。

`chat-ts/plugin.ts` 和 `autoreply-ts/plugin.ts` 通过 `build:fixtures` 生成 JS，分别作为 `ekdys-server` 的合成应用和可选扩展。前者持有消息状态，后者在 manifest 显式订阅 `message`，使用 SDK 组合处理器通过公开动作回复；构建将所用 helper 打包到独立的 `plugin.js`，测试部署时直接由现有 worker 执行。其网络、视图与授权由 [独立事件契约](../../../docs/contracts/host/events.md) 定义，不交给本地 echo/status 探针入口执行；参考旅程和故障结果见 [事件记录](../../../docs/development/m1/events.md)。

事件处理器的状态上限、回执归属与异常恢复由本目录的 Node `vm` 测试验证。`npm --prefix sdk/ts test` 会运行这些用例。实际执行与隔离由宿主和 worker 的回归验证。 [夹具测试](test/events.test.mjs)

`storage-js`是M2显式SQLCipher构建的受控记录与独立事件日志参考包，只声明AppHandle及两个optional/self存储能力。它将Rust注入的受信source作为record，选择普通读取、CAS文本写入或固定修订的范围读取；客户端不能借动作指定另一主体记录、SQL、路径或钥。事件发布分支只返回有界事件声明，实际记录事务及事件日志提交均由原Rust Host／Store执行，普通事件分支仅初始化声明式视图。

固定修订范围读取及受控分段上传只向JS处理器转发短元数据；正文由Rust有界处理。现有上限、授权及一次提交规则见[存储契约](../../../docs/contracts/host/storage.md)。修改后精确包摘要同步迁移，不保留旧摘要兼容。实际验证结果与尚未验证范围只见[进度](../../../docs/development/progress.md)，供钥、恢复及模块职责见[存储记录](../../../docs/development/m2/storage.md)。

`peer-ts`为client目标的同步PeerRequest生成器；`peer-async-ts`为同一参考插件身份的独立精确准入实现，使用`createWorkerPeerClient`在隔离worker内await原Host执行的TLS交换，再在同一VM反转返回正文以验证真实续算。两者均不持socket、配对／账号根、证书私钥或批准权。Node受信装配仍单独提供SDK绑定测试，不作为插件沙箱。`chat-ts`与`autoreply-ts`经共享Engine被CLI本地事件入口消费，用于无服务器双CLI旅程；这些都是合成夹具，文件传输／影院／漫画等正式业务未由此交付。协议见[P2P契约](../../../docs/contracts/host/peer-connections.md)。

`media-ts`是server目标的合成精确记录选择器，使用SDK公开`createMediaPreview`返回选择。测试按实际清单及构建 JS 核对包摘要；原Engine真实旅程复用同一Host、Store与计算worker，所选Linux另核对隔离媒体输出。它不提供媒体客户端路由或播放器。
