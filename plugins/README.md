<div align="center">

# 插件目录

[聊天](#聊天) · [AI Agent](#ai-agent) · [安装插件](#安装插件) · [开发插件](#开发插件) · [Ekdys 首页](../README.md)

![](../docs/assets/readme-divider.svg)

</div>

## 聊天

好友、私聊、群聊与消息搜索。需要部署服务端插件。[安装聊天](chat-ts/README.md#安装与使用) · [从源码构建](chat-ts/README.md#从源码构建) · [开放接口](chat-ts/docs/extensions.md)

## AI Agent

选择模型或自定义 HTTPS 网关，提问并审阅文件修改建议。[配置与使用](ai-agent/README.md)

## 安装插件

1. 打开「插件 → 添加插件」，选择本地插件或填写 GitHub Release 标签页链接。
2. 核对来源和权限。若填写 SHA-256，本地和普通 HTTPS 归档使用压缩文件摘要，目录、`plugin.json` 和 GitHub Release 使用插件包摘要。
3. 安装后确认必选权限并启用，从导航栏打开插件。可选权限按需授予。

[来源与校验](../docs/contracts/host/package-sources.md#图形客户端安装) · [权限管理](../docs/contracts/host/client-ui.md#交互与失效)

## 实时预览

准备 Node.js 24.22.2 和支持预览的 Ekdys 桌面客户端。在仓库根目录运行一次 `npm ci --ignore-scripts`，按需选择预览目标。

| 目标 | 命令 |
| --- | --- |
| 聊天工作区 | `npm --prefix plugins/chat-ts run dev` |
| 聊天管理设置 | `npm --prefix plugins/chat-ts run dev -- --target server` |
| AI 助手 | `npm --prefix plugins/ai-agent run dev` |

看到 `Preview ready` 后，保存源码即可刷新。关闭窗口或按 Ctrl+C 结束，预览数据随窗口清空。[预览设置](../sdk/ts/GUIDE.md#预览数据)

## 开发插件

- 新建项目从 [SDK 入门](../sdk/ts/README.md) 开始，按需声明[插件权限](../docs/contracts/host/plugin-host.md#manifest-版本-1)。
- 已有项目在插件目录运行 `npm run build`。从仓库根目录运行时会构建[全部第一方插件](packages.txt)，缺少 SDK 时自动构建。
- 发布时递增 `package.json` 中的版本，上传归档和校验清单。聊天的客户端和服务端共用同一版本。[发布流程](../.github/workflows/plugin-packages.yml) · [服务端部署](../docs/development/local-servers.md#远程管理与受信部署计划)
