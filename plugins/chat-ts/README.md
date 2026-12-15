<div align="center">

<img src="assets/logo.svg" alt="Ekdys 聊天" width="80" height="80">

# Ekdys 聊天

**适用于 Ekdys 的即时通信插件**

用户使用 Ekdys 账号添加好友、发起私聊或参与群聊。聊天记录加密保存在所连接的服务器上，服务端按会话成员身份控制访问。

[![Plugin SDK · TypeScript](https://img.shields.io/badge/plugin_SDK-TypeScript-315F89?style=flat-square)](../../sdk/ts/README.md)&nbsp;[![Target · Client + Server](https://img.shields.io/badge/target-Client%20%2B%20Server-526B71?style=flat-square)](#安装与使用)

[安装与使用](#安装与使用) · [从源码构建](#从源码构建) · [开放接口](docs/extensions.md) · [Ekdys 首页](../../README.md)

![](../../docs/assets/readme-divider.svg)

</div>

## 安装与使用

1. **管理员部署服务。** 安装 `dist/server`，绑定同次构建的客户端包摘要，再把公开服务器配置交给成员。两端的插件 ID 均为 `dev.ekdys.chat-ts`。 [本机部署](test/integration/README.md)
2. **成员安装并启用聊天。** 在「插件 → 添加插件」选择 `dist/client`，Android 使用客户端归档。启用时须同意「使用已登录的账号」，聊天通知按需授权。导航栏的「聊天」入口随安装出现。未授予必选权限时，可从该入口打开「插件未启用」页面，点击「去启用」返回插件管理。导入服务器配置后，可从已启用的聊天工作区登录自己的 Ekdys 账号。 [客户端安装方式](../README.md#安装插件)
3. **发起会话。** 点击会话列表上方的 **+** 添加好友或创建群聊，选择会话后即可发送消息。

以上包目录相对于 `plugins/chat-ts/`。

## 主要操作

| 操作入口 | 功能 |
| --- | --- |
| 消息气泡 | 引用文本消息，或在服务器设定的时限内撤回。长按附件卡片或展开后的文件信息可打开操作菜单，桌面端也可右键打开。菜单支持引用、复制附件和另存为，自己发送的消息可撤回。macOS 和 Android 可将复制的附件粘贴到输入框，确认后发送。 |
| 输入框旁的 **+** | 窄屏在输入栏下方展开两行四列的附件区，「图片」和「文件」从左上方排列。超过八个入口时可横向翻页。宽屏打开加号旁的菜单。可多选图片和文件，macOS 与 Android 可直接在输入框粘贴附件。确认页可查看预览、移除单项并一次发送。 |
| 会话区域 | macOS 主窗口可拖入单个受支持的附件。点击附件接收并展开，可同时展开多项。未查看的附件显示类型缩略图、文件名和大小。已预览的附件直接显示内容，文本使用可选取、可滚动的等宽代码块。点击图片打开全窗查看器，可切换当前消息窗口中的图片、缩放、另存为和关闭。信息按钮按需显示原文件名、像素尺寸和大小。音视频通过播放器控制。无法预览的文件显示文件信息和接收状态。 |
| 会话右上角 | 打开三点菜单查找聊天记录、置顶会话或删除好友。免打扰会话仍显示未读数。 |
| 群聊 | 在输入框键入 `@` 选择成员。群管理者可发出邀请、审核申请或调整成员角色。 |
| 插件权限 | 想接收聊天通知时，授予聊天通知权限，并在系统设置中允许 Ekdys 发送通知。 |
| 服务端插件管理 → 插件设置 | 查看聊天用户和群组，管理禁言、屏蔽词、撤回时限及附件格式。 |

[会话界面](docs/protocol.md#客户端会话界面) · [聊天管理](docs/protocol.md#聊天管理与屏蔽词)

### 配置附件

打开「服务端插件管理 → 插件设置 → 附件」。默认允许 `png,txt,csv,json,m4a,mp4,jpeg`，可启用 `pdf` 或填入 `none` 关闭新附件。`jpeg` 规则适用于 `.jpg` 和 `.jpeg`。批量件数可设为 1 至 4 件，默认 4 件。单个文件上限在「服务器管理 → 文件传输上限」设置，默认开启并设为 1 GiB，可调整或关闭。当前图形聊天的分片附件通道可处理至多 512 KiB。TXT、CSV 和 JSON 还受 4,608 字节的文本校验上限约束。旧聊天配置中的格式和件数继续生效，单件大小由服务器设置。传输还受聊天存储的剩余容量约束。调整设置后，已发送的附件仍按原会话权限查看。 [附件协议](docs/protocol.md#图片视频与文件边界)

通过「文件」选择 M4A 音频或 MP4 视频，可在确认弹窗和收到的消息卡片中打开播放。macOS 与 Android 使用系统播放器。播放范围为 AAC 音频及 H.264 视频，可含 AAC 音轨，最长 30 秒，视频长边至多 1,280 像素、短边至多 720 像素。选择符合上限的片段，媒体按原字节分片发送。PDF 显示文件图标、文件名和体积。无法发送的候选以红色文件图标标记。 [编解码与保护范围](docs/protocol.md#大附件与音视频)

## 从源码构建

在 `plugins/chat-ts` 运行 `npm run dev` 可打开本地示例会话，试用发送、引用、撤回、置顶、静音和历史搜索。搜索范围为预览窗口中保留的消息。保存客户端源码后，窗口会保留当前会话和打开的菜单或搜索页。运行 `npm run dev -- --target server` 可用临时账号和记录预览管理员设置。重置或关闭窗口即可清空预览数据。 [首次准备](../README.md#实时预览)

从 Ekdys 仓库根目录运行。两端清单和处理器检查通过后，构建分别写入 `plugins/chat-ts/dist/client` 和 `plugins/chat-ts/dist/server`。 [SDK 构建指南](../../sdk/ts/GUIDE.md#在仓库中构建与测试)

```sh
npm ci --prefix sdk/ts --ignore-scripts --no-audit --no-fund
npm --prefix sdk/ts run build
node plugins/build.mjs chat-ts
```

<details>
<summary>生成可安装的归档</summary>

每条命令使用一个新目录，在其中生成 `ekdys-plugin.tar.gz`。命令输出的 JSON 可通过受信渠道提供给安装者，用于「归档和插件包摘要」字段。 [通用打包说明](../../docs/plugins/system.md#构建插件包归档)

```sh
python3 -m scripts.build.plugin plugins/chat-ts/dist/client .cache/chat-package/client
python3 -m scripts.build.plugin plugins/chat-ts/dist/server .cache/chat-package/server
```

</details>

发布制品后，客户端可粘贴 GitHub Release 标签页链接安装，并从插件菜单按清单的 `repository` 检查同一发布系列的更新。客户端包内容变化时，管理员需绑定新摘要。服务端更新通过签名部署计划发布。 [客户端更新](../../docs/contracts/host/package-sources.md#客户端插件更新) · [服务端发布](../../docs/development/local-servers.md#远程管理与受信部署计划)

macOS 上可用 `python3 -m scripts.checks.client native --flutter /path/to/flutter/bin/flutter --chat-package plugins/chat-ts/dist/client` 验证已安装包、授权及宽窄屏呈现。将 `native` 换为 `check` 会运行客户端检查和已安装包的授权测试，换为 `account` 会补验同一账号连接内的插件会话。 [本机聊天测试](test/integration/README.md)

两端的插件包均包含静态资源 `logo.png`，清单记录其大小和 SHA-256。矢量源文件位于 `assets/logo.svg`。修改后，在仓库根目录安装 `resvg-py` 和 Pillow，运行以下命令重建预览。

```sh
python3 -c 'from pathlib import Path; from scripts.build.logos import png; assets = Path("plugins/chat-ts/assets"); png(assets / "logo.svg", assets / "logo.png", 128)'
```

## 源码布局

- `src/client/` 提供工作区、好友申请和群聊交互。 [客户端入口](src/client/plugin.ts)
- `src/server/` 负责访问检查、消息存储和聊天管理。 [服务端入口](src/server/plugin.ts)
- `src/shared/` 定义两端共用的消息限额、引用、提及和群角色规则。 [角色规则](src/shared/group-roles.ts)
- `examples/` 提供公开接口消费者。 [开放接口](docs/extensions.md)
- `test/` 包含构建时处理器检查、安装端回归、真实 worker 和回环验收。 [回环与手工验收](test/integration/README.md)

聊天服务端提供选定群的概览及选定会话的本人未读数，供获准插件查询。 [开放接口与接入示例](docs/extensions.md)

## 语言文件

两端各自维护语言表，默认回退到英文。添加语言时，复制该目标的 `en.json`，修改翻译和 `locale`，再把语言代码加入相应的 `index.json`。构建时会校验键名并将文案打入各自的包。 [客户端语言索引](src/client/languages/index.json) · [服务端语言索引](src/server/languages/index.json)

管理员可在服务端插件设置的屏蔽词列表中导入 UTF-8 JSON，例如 `{"words":["示例"]}`。文件上限为 8 KiB，每次最多 16 个词，每词最多 32 个 UTF-8 字节。确认后逐个添加，已有词保留。连接中断或词表已满时可核对已确认的数量和最新词表。
