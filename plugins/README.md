<div align="center">

# 插件目录

本目录收录 Ekdys 第一方插件。每个插件维护自己的源码、资源、使用说明、业务接口、接入示例和专项测试。

[聊天](#聊天) · [AI Agent](#ai-agent) · [安装插件](#安装插件) · [开发插件](#开发插件) · [Ekdys 首页](../README.md)

![](../docs/assets/readme-divider.svg)

</div>

## 聊天

聊天插件提供好友管理、私聊、群聊和消息搜索。管理员可管理聊天用户和群组，设置屏蔽词及消息撤回时限。 [安装聊天](chat-ts/README.md#安装与使用) · [从源码构建](chat-ts/README.md#从源码构建) · [聊天开放接口](chat-ts/docs/extensions.md)

## AI Agent

本机选择 GPT、Claude、DeepSeek、Gemini 或自定义 HTTPS 网关，审阅任务并查看单轮模型回复。 [模型配置、构建与使用](ai-agent/README.md)

## 规划中的插件

- 媒体源、解码和播放的待定范围见路线图。 [音视频播放](../docs/development/roadmap.md#音视频播放)
- 远程控制的会话、平台角色及验收要求见路线图。 [远程控制](../docs/development/roadmap.md#远程控制)

## 安装插件

打开「插件 → 添加插件」。macOS 和 Linux 可选择构建目录或归档，Android 可选择归档。也可选择「GitHub 发布」，填入对应插件 Release 的标签链接。

可填写预期插件包摘要 `sha256`。安装归档时，还可同时核对归档摘要 `archiveSha256`。已安装的插件可从其导航入口打开工作区。启用时须同意全部必选权限，可选项按需授予。 [来源与完整性校验](../docs/contracts/host/package-sources.md#图形客户端安装) · [启用与授权](../docs/contracts/host/client-ui.md#交互与失效)

## 实时预览

准备 Node.js 24.22.2 和支持预览的 Ekdys 桌面客户端。首次在仓库根目录安装共享依赖。

```sh
npm ci --ignore-scripts
```

进入 `plugins/chat-ts` 或 `plugins/ai-agent`，运行 `npm run dev`。也可从仓库根目录任选一条命令。

```sh
npm --prefix plugins/chat-ts run dev
npm --prefix plugins/chat-ts run dev -- --target server
npm --prefix plugins/ai-agent run dev
```

聊天插件默认显示会话，加 `--target server` 可打开管理员设置。在设置中修改禁言状态、词条或撤回时间，结果只写入当前窗口的临时记录。看到 `Preview ready` 后，修改所选目标的源码、导入的模块、语言、清单或资源并保存。输出变化时原窗口自动更新。关闭窗口或按 Ctrl+C 结束。真实账号和网络功能通过安装包验证。

首次启动自动构建缺失的 SDK。默认依次检查仓库内的桌面 Debug、Release 构建和系统登记的客户端，跳过缺少预览协议的版本。使用便携版时可用 `EKDYS_CLIENT` 指定应用目录或可执行文件。 [客户端构建](../apps/ekdys-client/README.md#构建与检查) · [SDK 预览说明](../sdk/ts/README.md#实时预览插件)

## 开发插件

插件调用 SDK 及宿主公开能力。业务规则、翻译与权限用途随插件维护；通用权限、账号、存储、执行与平台适配由各自宿主模块维护。测试包只要面向特定业务接口，就随该插件维护。用于验证宿主公共行为的合成插件位于共享夹具目录。 [工程规范](../docs/development/engineering.md#清晰且统一的命名) · [宿主测试夹具](../tests/fixtures/plugins/README.md)

在项目根目录的 `package.json` 中维护 `name`、`version` 和可选的 `author`、`description`、`repository`。各端的 `src/<目标>/plugin.json` 声明清单格式 `formatVersion`、宿主接口版本 `apiVersion`、权限、贡献和插件依赖。SDK 根据目录生成安装清单及资源表，将 TS／JS 和依赖打成单个 `plugin.js`，在成品清单中写入 `main: "plugin.js"`，插件通过 `globalThis.handle` 接收调用，脚本总计最多 1 MiB。服务端包由管理员按签名部署策略选用。 [SDK 入门](../sdk/ts/README.md) · [清单字段](../docs/contracts/host/plugin-host.md#manifest-版本-1) · [包格式](../docs/contracts/host/package-admission.md#格式上限与失败) · [服务端部署](../docs/development/local-servers.md#远程管理与受信部署计划)

第三方插件可以使用 SDK 的 `ekdys-plugin init` 初始化空白项目结构，完成插件后用 `ekdys-plugin build` 导出安装包和发布附件。 [构建与导出](../sdk/ts/README.md#构建并导出插件)

SDK 和第一方插件共用 npm 工作区与根目录锁文件。通过 `@ekdys/plugin-sdk` 导入运行时函数和类型。在插件目录执行 `npm run build` 构建当前项目，从仓库根目录执行 `npm run build` 批量构建并检查第一方包。首次构建会自动补齐 SDK。发布目标由同一份清单选择。 [包清单](packages.txt)

修改插件发版时递增其 `package.json` 版本。聊天的客户端和服务端使用同一插件版本，并同时发布到 `plugin-chat-ts-v<版本>`。AI Agent 使用 `plugin-ai-agent-v<版本>`。每个 Release 提供归档和校验清单，客户端按插件清单声明的 `#release=插件标识` 查找同一系列的新版并校验附件。服务端归档由管理员按独立签名的部署计划选用。 [发布工作流](../.github/workflows/plugin-packages.yml) · [GitHub Releases](https://github.com/verloren-droom/Ekdys/releases)
