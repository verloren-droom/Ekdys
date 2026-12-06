<div align="center">

<img src="apps/ekdys-client/assets/brand/logo.svg" alt="Ekdys" width="96" height="96">

# Ekdys

**支持自托管的开源插件平台**

Ekdys 提供原生图形客户端、命令行工具和 TypeScript SDK。客户端插件可在本机独立运行，也可通过 CLI 连接自托管服务端，使用账号认证和数据共享功能。

[![License · MIT](https://img.shields.io/badge/license-MIT-385F55?style=flat-square)](LICENSE)&nbsp;[![Core · Rust](https://img.shields.io/badge/core-Rust-975B47?style=flat-square)](docs/architecture/overview.md)&nbsp;[![Client · Flutter](https://img.shields.io/badge/client-Flutter-326E8C?style=flat-square)](apps/ekdys-client/README.md)&nbsp;[![Plugin SDK · TypeScript](https://img.shields.io/badge/plugin_SDK-TypeScript-315F89?style=flat-square)](sdk/ts/README.md)

[快速开始](#快速开始) · [插件目录](plugins/README.md) · [开发文档](docs/README.md) · [参与贡献](CONTRIBUTING.md)

![](docs/assets/readme-divider.svg)

</div>

## 插件运行方式

图形客户端呈现插件界面并收集用户输入。CLI 管理本机插件和授权，由 worker 执行插件脚本。需要远端能力时，CLI 通过认证加密连接访问服务端，服务端核验授权并调度自己的 worker。

```mermaid
flowchart LR
    accTitle: Ekdys 插件的执行位置
    accDescr: 客户端界面经 CLI 使用本地插件，或连接运行服务端插件的自托管服务器。
    ui["客户端界面"] --> cli["CLI"]
    cli -->|"核验授权"| local["本地 worker 执行插件"]
    cli <-->|"认证加密连接"| server["自托管服务器"]
    server -->|"核验授权"| remote["服务端 worker 执行插件"]
    classDef host fill:#e0f0eb,stroke:#438778,color:#173e35
    classDef plugin fill:#e9edf8,stroke:#7886b5,color:#2d3658
    class cli,server host
    class local,remote plugin
```

[宿主与权限](docs/contracts/host/plugin-host.md) · [架构总览](docs/architecture/overview.md)

## 快速开始

**使用客户端**　从源码构建 macOS 或 Android 客户端，打开「插件 → 添加插件」，核对来源并安装插件包。启用时按提示确认所需权限。 [客户端构建](apps/ekdys-client/README.md#构建与检查) · [插件安装](plugins/README.md#安装插件) · [平台支持](docs/clients/platforms.md#客户端目标矩阵)

**自建服务器**　启动 `ekdys-server` 并部署所需的服务端插件。普通用户和管理员导入同一份公开连接配置，使用各自的邮箱和密码登录。 [启动配置](docs/development/local-servers.md#标准服务端启动配置)

### 运行本地插件示例

计数器示例使用 CLI 和 worker 验证控件递增、重置和权限撤销。在仓库根目录执行以下命令。 [Rust 环境准备](docs/development/m1/local-host.md#环境与重现)

```sh
RUSTC="$(rustup which --toolchain 1.99.1 rustc)" \
  rustup run 1.99.1 cargo build --locked -p ekdys-cli -p ekdys-worker --bins
target/debug/ekdys-cli widget-fixture tests/fixtures/plugins/widget-js
```

成功输出包含 `state/view/action round trip completed`。 [示例源码](tests/fixtures/plugins/widget-js/plugin.js)

## 编写插件

用 TypeScript 或 JavaScript 编写处理程序，在 `plugin.json` 声明运行目标、入口及所需权限。客户端插件可注册导航入口并提供声明式控件；需要共享数据的业务可以配套交付服务端包。 [SDK 入门](sdk/ts/README.md) · [控件参考](docs/contracts/host/widgets.md) · [打包与安装](plugins/README.md#开发插件)

---

[更新日志](CHANGELOG.md) · [工程与测试](scripts/README.md) · [安全模型](docs/security/overview.md) · [路线图](docs/development/roadmap.md)
