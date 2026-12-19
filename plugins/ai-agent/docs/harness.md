# AI Agent Harness 插件开发

客户端脚本负责模型设置、模型目录与单轮提问。各提供方的请求结构、回复与用量解析都在 TypeScript 模块内。CLI 执行受信 HTTPS 操作，客户端持有当前工作区的内存凭据并呈现接收方。 [宿主契约](../../../docs/contracts/host/widgets.md#受信-https-请求) · [提供方实现](../src/client/providers.ts) · [安装与平台](../README.md)

## 当前工作区

页首显示活动提供方，滚动区显示本次问答。宽窗口分别约束正文与编辑器行宽，编辑器下方排列加号、模型入口和发送按钮。矮窗口把模型入口收为图标，保留可访问名称。交互参考 dsh-Go 的工作区、历史入口和运行中断布局。 [dsh-Go 界面参考](https://github.com/ccch1mneyyy/dsh-Go/blob/main/README.md)

首次连接时，CLI 在受信输入确认后使用认证 HTTPS GET 读取提供方目录。目录回执按宿主的有界投影截断，界面分组呈现并标明未完整读取。Google 目录按 `generateContent` 过滤，并转交提供方声明的输入上限。刷新目录时复用当前工作区确认过的 GET 地址，收到有效目录后才替换列表。切换提供方需重新连接。选择模型时绑定精确接收方，切换模型保留文字草稿，文件选段按原接收方失效。

模型搜索按名称在已加载目录中筛选。搜索表单和结果分页只更新插件实例状态。选择结果使用其原目录索引和模型请求描述，仍由 CLI 核对接收方。返回目录恢复搜索前的页码。

单轮回应携带可选的提供方输入 token 统计。插件按当前模型判断是否有可信输入上限，生成通用用量显示。Flutter 只消费文案及可选比例。

插件脚本只在实例状态保留最近 5 条成功问答及原模型名称，超过容量时移除最早一条。历史列表呈现问题摘要，点开进入显示问答和原模型的只读页面。新提问返回当前模型的输入区。单轮请求只接收本次输入及用户选择的片段，历史留在工作区。Flutter 显示等待状态并持有停止句柄，CLI 复核结果。停止发生在可能交付后时，按结果未知呈现并保留草稿，外部服务可能继续处理或计费。 [使用步骤](../README.md#提问与回看)

导航、页面、表单及错误提示使用插件自己的中英文语言表。构建检查键、占位符和文案长度，并从语言表生成导航入口。默认英文，简体中文随客户端语言生效。快照只为变化的文案提供覆盖，问题及回复由默认视图传递。 [英文](../src/client/i18n/en/workspace.json) · [简体中文](../src/client/i18n/zh/workspace.json)

## 本机 CLI

接入本机第三方 CLI 属于单独的执行能力。桌面 CLI 与手机应用分别评估。dsh-Go 的 Linux 环境归该应用所有，跨应用调用需要明确对外接口。

桌面 Codex 提供从 stdin 读取提示、JSONL 输出和临时会话。桌面 dsh 提供 headless 单次请求和 ACP stdio；单轮提问可先验证 headless，需要流式交互或审批再接入 ACP。只读沙箱仍可能读取文件，两者均需单独验证纯问答权限。接入时核实版本、身份、收件方、工具范围与取消结果。在设置里明确选择执行端；已经提交的 CLI 请求不得静默切换至另一份凭据和计费的 API。 [Codex 非交互模式](https://developers.openai.com/codex/noninteractive/) · [dsh 命令手册](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/cli-help.md#dsh-headless) · [dsh-Go 架构](https://github.com/ccch1mneyyy/dsh-Go/blob/HEAD/docs/architecture.md)

## 模型请求与应用分发

标准客户端包含受信 HTTPS 请求进程。AI 插件包包含 TypeScript 编译产物、清单及静态图标资源。目录、模型 API 和界面更新可单独交付插件包。通过 HTTPS 请求能力提交接收方、请求描述、输入位置和返回字段选择。凭据保存在当前工作区并经匿名管道交付，CLI 使用共享传输验证对端。 [共享传输](../../../crates/ekdys-peer/src/https.rs)

第三方 CLI 执行需要独立的授权和平台隔离验证。

## 后续宿主接入设计

### 任务生命周期

| 模块 | 职责 |
| --- | --- |
| Harness 插件 | 定义用户操作、提示和工具意图，组织任务视图，呈现进度及变更建议 |
| CLI 与受信宿主 | 管理插件实例、授权、任务句柄和受控工具，按已批准的接收方执行请求 |
| Flutter | 呈现工作区、任务状态和受信确认，转发用户动作，管理当前工作区的凭据输入和内存副本 |

参考 DeepSeek Harness 将模型适配、工具、任务协调分别定义为可组合服务的方式。Ekdys 的插件只消费声明过的接口，CLI 选定受信提供者并执行授权。模型适配、工具适配和脚本执行后端可以独立替换。 [DeepSeek Harness 架构](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md#capability-seams)

参考其类型化事件和可撤销注册。首版只定义任务事件、审批和停止，流式片段用于临时呈现。CLI 按实例代次清理操作、订阅和任务，取消并等候受控资源收尾。需要持久恢复时再定义受保护的任务记录。 [DeepSeek Harness 事件](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md#events) · [Cordis 生命周期说明](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/cordis-primer.md)

## 任务接口草案

以下 TypeScript 表示建议的调用形状，供 SDK、CLI 和受信模型适配对齐。接口名与类型尚未进入 `@ekdys/plugin-sdk`。

```ts
type AgentState = "queued" | "running" | "waitingForApproval" |
  "completed" | "failed" | "cancelled" | "unknown";

type AgentEvent =
  | { cursor: string; kind: "text"; text: string }
  | { cursor: string; kind: "approval"; approvalId: string }
  | { cursor: string; kind: "state"; state: AgentState; code?: string };

interface AgentTasks {
  discover(): { profiles: readonly string[]; tools: readonly string[] };
  start(input: {
    requestId: string;
    instruction: string;
    workspaceRef: string;
    profileId: string;
  }): { taskId: string };
  read(input: { taskId: string; after: string | null; limit: number }): {
    events: readonly AgentEvent[];
    nextCursor: string | null;
    state: AgentState;
  };
  cancel(input: { taskId: string }): { state: AgentState };
}
```

`discover` 返回当前平台和授权范围内的配置标识。插件提供模型配置及请求描述。宿主核对接收方及预算，绑定任务和已批准的数据范围，开始每项受保护操作时复核授权。工具需要确认时，只接受原受信界面对该 `approvalId` 的决定。切换接收方或扩大范围需要用户重新确认。

任务事件由 CLI 按顺序编号和有界缓存。客户端从最后一个成功消费的游标恢复同一任务。游标超出保留窗口时显示当前状态和可用的有界预览，正文缺失时提示重读或中断。按活跃订阅批量呈现，避免按 token 唤醒 worker 或重建界面。回调按插件实例和任务复核。取消立即撤掉继续交付的资格，并由 CLI 停止网络流及收尾。若无法确认上游是否接收，显示结果未知及计费可能性。重复的本地启动请求用原 `requestId` 查同一任务，重新生成需要用户主动开始新任务。

CLI 对任务设定输入／输出、工具轮次、并行、队列、耗时、流量和费用上限。慢消费、超时或配额耗尽时取消或明确失败。明文上下文与生成片段默认只留在任务内存，退出账号或撤权时回收。真实服务商接入前，按 O-07 明确凭据轮换、允许的出站目标、代理可见性、保留和计费政策。 [需求与未决项](../../../docs/product/requirements.md) · [加密基线](../../../docs/security/cryptography.md)

## 编码工作区

当前 macOS 已接入用户主动打开的单文件差异审阅器，可按片段选择和撤回修改。授权工作区目录、让模型读取文件和自动任务仍属于下述规划。 [审阅片段修改](../README.md#审阅片段修改)

工作区由用户选定一个项目根，受信界面确认后由 CLI 签发限期的 `workspaceRef`，绑定当前用户和插件实例。首版工具限定为有界文件读取、文本搜索和生成可审阅的补丁提案。受控读取解析路径后仍需核对已打开对象位于授权根内，并排除私密配置、凭据、外部链接和构建产物。读取项目、向所选模型披露文件和实际修改项目使用各自的授权。补丁附目标与基准修订，由用户审阅。命令执行、自动应用补丁、远程控制及后台监听属于后续独立能力。

文件、提示及模型响应按不可信数据处理。插件可提出合规工具请求，CLI 检查当前任务、操作和对象范围。模型链接、代码和补丁按界面内容展示。

## 设备发现与远程开发

同账号的手机和电脑可在「用户 → 我的设备」相互发现。选择在线设备发出连接邀请，由对方确认或拒绝。双方均可结束本次确认，隐藏本机、退出、离线或超时会使确认失效。账号服务只保留这次邀请的状态。项目目录、模型设置和代码片段留在所属端。 [同账号连接确认契约](../../../docs/contracts/host/accounts.md#同账号设备连接确认)

dsh-Go 的账号目录列出可连接的电脑，手机可扫码并显示一次性确认码，由用户在电脑上输入。后续用已固定的设备指纹验证对端。它还提供 WebRTC 数据通道、路由选择和经主机密钥校验的 SSH 转发。Ekdys 可复用自己已有的双向 TLS、精确指纹与可撤销配对，单独处理发现与传输。 [账号目录与指纹](https://github.com/ccch1mneyyy/dsh-Go/blob/29e4803ee761e0308018cd81c446aad6af9515e1/app/lib/remote/relay/dsh_remote_backend.dart) · [扫码与双端确认](https://github.com/ccch1mneyyy/dsh-Go/blob/29e4803ee761e0308018cd81c446aad6af9515e1/app/lib/state/remote_pairing_state.dart) · [WebRTC 数据通道](https://github.com/ccch1mneyyy/dsh-Go/blob/29e4803ee761e0308018cd81c446aad6af9515e1/app/lib/remote/relay/webrtc_peer.dart)

手机远程开发还需接入受信界面的设备配对、加密直连与项目授权。电脑选定项目目录，独立核对手机身份后授予目录权限。手机逐段确认，电脑提交前复核配对、目录授权和文件基准修订，重复确认只返回同一已知结果。电脑可随时停止共享。设备地址变化时仍须验证原设备身份。已配对的局域网直连可独立于账号服务器；跨网寻址和中继需另行接入与验收。 [对等连接契约](../../../docs/contracts/host/peer-connections.md)

## 开发与验证

1. 先用 TypeScript SDK 的声明式控件和合成任务结果制作工作区，验证运行、完成、失败和停止状态。 [SDK 指南](../../../sdk/ts/GUIDE.md)
2. 在宿主接口实现后，通过版本匹配的 SDK 提交任务意图。现有客户端同步处理器每次只返回一个有界结果，长期任务由 CLI 持有。第三方纯 JS 依赖可在构建时合入 `plugin.js`，模型网络、文件和进程操作走受信接口。 [插件构建](../../README.md#开发插件) · [脚本契约](../../../docs/contracts/host/plugin-host.md#同步脚本与结果)
3. 用合成模型覆盖准入拒绝、限流、慢消费、重复启动、取消、断线续读、未知结果及旧代次丢弃。接入真实模型前验证出站目标、凭据与接收方隔离。按受支持平台验证工作区交互、系统可访问性和清理。分别测量空置、首片段、主动取消及任务完成的增量 CPU、内存和延迟。
