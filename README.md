<div align="center">

<img src="apps/ekdys-client/assets/brand/logo.svg" alt="Ekdys" width="96" height="96">

# Ekdys

**支持自托管的开源插件平台**

插件可在本机运行，也可部署到自己的服务器。

[![License · MIT](https://img.shields.io/badge/license-MIT-385F55?style=flat-square)](LICENSE)&nbsp;[![Core · Rust](https://img.shields.io/badge/core-Rust-975B47?style=flat-square)](docs/architecture/overview.md)&nbsp;[![Client · Flutter](https://img.shields.io/badge/client-Flutter-326E8C?style=flat-square)](apps/ekdys-client/README.md)&nbsp;[![Plugin SDK · TypeScript](https://img.shields.io/badge/plugin_SDK-TypeScript-315F89?style=flat-square)](sdk/ts/README.md)

[下载客户端](https://github.com/verloren-droom/Ekdys/releases/latest) · [插件目录](plugins/README.md) · [文档](docs/README.md) · [参与贡献](CONTRIBUTING.md)

![](docs/assets/readme-divider.svg)

</div>

## 快速开始

- [使用客户端](apps/ekdys-client/README.md)　打开「插件 → 添加插件」，选择[安装来源](plugins/README.md#安装插件)并确认权限。
- [自定义主题](apps/ekdys-client/themes/README.md)　在「设置 → 外观」导入或编辑主题。
- [自建服务器](apps/ekdys-server/README.md#快速部署)　配置 TLS 和插件，启动 `ekdys-server`。
- [开发插件](sdk/ts/README.md)　使用 TypeScript 或 JavaScript [创建和打包插件](plugins/README.md#开发插件)。

## 运行本地示例

在仓库根目录运行[计数器](tests/fixtures/plugins/widget-js/plugin.js)。[环境准备](docs/development/m1/local-host.md#环境与重现)

```sh
RUSTC="$(rustup which --toolchain 1.99.1 rustc)" \
  rustup run 1.99.1 cargo build --locked -p ekdys-cli -p ekdys-worker --bins
target/debug/ekdys-cli widget-fixture tests/fixtures/plugins/widget-js
```

成功后可看到 `state/view/action round trip completed`。

---

[更新日志](CHANGELOG.md) · [平台支持](docs/clients/platforms.md#客户端目标矩阵) · [架构](docs/architecture/overview.md) · [安全](docs/security/overview.md) · [路线图](docs/development/roadmap.md)
