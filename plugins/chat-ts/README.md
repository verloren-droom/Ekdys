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

1. 管理员[部署聊天服务](test/integration/README.md)，绑定同次构建的客户端包摘要，将公开服务器配置交给成员。
2. 成员[安装聊天](../README.md#安装插件)，确认「使用已登录的账号」权限并启用插件。在「设置 → 连接」导入配置并登录。
3. 点击会话列表上方的 **+** 添加好友或创建群聊，选择会话后发送消息。

## 主要操作

| 任务 | 操作 |
| --- | --- |
| 引用或撤回 | 长按消息，桌面端也可右键。撤回仅限本人发送且在时限内的消息。 |
| 发送附件 | 点击输入框旁的 **+** 选择图片或文件，确认后发送。macOS 和 Android 还支持粘贴附件。 |
| 查看附件 | 点击附件展开内容。图片可缩放、切换和另存，M4A 和 MP4 使用内置播放器。 |
| 管理会话 | 从右上角菜单搜索记录、置顶、设置免打扰或删除好友。 |
| 提及成员 | 在群聊输入框键入 `@`，选择成员。 |
| 接收通知 | 在插件权限与系统设置中允许通知。 |

管理员在「服务端插件管理 → 插件设置」管理用户、群组、禁言、屏蔽词和撤回时限。可导入 UTF-8 JSON 词表，如 `{"words":["示例"]}`。[聊天管理](docs/protocol.md#聊天管理与屏蔽词)

### 配置附件

在「插件设置 → 附件」配置格式和批量件数（1–4 件）。默认允许 `png,txt,csv,json,m4a,mp4,jpeg`，可启用 `pdf` 或填入 `none` 停止接收新附件。`jpeg` 同时适用于 `.jpg`。

单个文件的默认上限为 1 GiB，可在「服务器管理 → 文件传输上限」调整或关闭。发送仍受可用存储和文件格式限制。[附件规则](docs/protocol.md#图片视频与文件边界) · [音视频支持](docs/protocol.md#大附件与音视频)

## 从源码构建

在仓库根目录运行以下命令。

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm --prefix plugins/chat-ts run build
```

`plugins/chat-ts/dist/` 下的 `client/` 和 `server/` 分别用于客户端安装和服务端部署。`release/` 包含两端的归档和 `checksums.json`。客户端包变更后，管理员需绑定新摘要。

[实时预览](../README.md#实时预览) · [本机验收](test/integration/README.md) · [客户端更新](../../docs/contracts/host/package-sources.md#客户端插件更新) · [服务端发布](../../docs/development/local-servers.md#远程管理与受信部署计划)

## 源码布局

[客户端](src/client/plugin.ts) · [服务端](src/server/plugin.ts) · [群角色规则](src/shared/group-roles.ts) · [开放接口与示例](docs/extensions.md) · [图标](../../assets/logos/README.md)

## 语言文件

在[客户端](src/client/i18n/en/workspace.json)或[管理端](src/server/i18n/en/administration.json)的 `i18n/` 下添加语言目录和分组。SDK 自动检查参数并生成类型和导航标题。[多语言用法](../../sdk/ts/GUIDE.md#多语言)
