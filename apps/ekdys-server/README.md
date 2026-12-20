<div align="center">

<img src="assets/logo.svg" alt="Ekdys Server 标志" width="88" height="88">

# Ekdys Server

自托管服务端，运行插件并提供账号登录、访问控制和数据共享。

[下载服务端](https://github.com/verloren-droom/Ekdys/releases?q=server-v&expanded=true) · [快速部署](#快速部署) · [常用操作](#常用操作)

</div>

## 快速部署

### 1. 下载并校验

macOS 和 Linux 从 `server-v<版本>` 发行下载对应的归档和 `server.json`。

| 平台 | 归档 | 构建类型 |
| --- | --- | --- |
| macOS ARM64 | `ekdys-server-<版本>-macos-arm64.tar.gz` | SQLCipher |
| Linux x64 | `ekdys-server-<版本>-linux-x64.tar.gz` | Reference |

将 `archive` 设为下载的文件路径，按 `server.json` 核对摘要。

```sh
openssl dgst -sha256 "$archive"
```

Windows x64 在 WSL 2 中使用同一个 Linux x64 归档和 `server.json`。 [WSL 2 部署步骤](deploy/windows/README.md)

### 2. 解压并配置

解压后保留目录结构，运行内置配置向导。

```sh
mkdir -m 700 ekdys-server && tar -xzf "$archive" -C ekdys-server
cd ekdys-server
./ekdys-server setup
```

首次创建管理员时指定尚不存在的部署目录，分别保管密钥、密码和收据。可按需配置并测试发信邮箱。 [账号和邮件配置向导](../../docs/development/private-setup.md)

### 3. 启动服务

按示例准备 TLS、启动配置和服务端插件。 [启动配置示例](../../docs/development/local-servers.md#标准服务端启动配置) · [插件部署](../../plugins/README.md)

将 `startup_file` 设为配置文件的绝对路径，`startup_sha256` 设为独立核对过的摘要。默认监听自动选定的私网 IPv4 地址，可用 `bindAddress` 指定。TLS 证书须包含对应的 IP SAN。

```sh
./ekdys-server --serve-config "$startup_file" "$startup_sha256"
```

## 常用操作

| 任务 | 入口 |
| --- | --- |
| 查看版本、架构和构建类型 | `./ekdys-server update build-info` |
| 查看启动选项 | `./ekdys-server --help` |
| 连接服务器 | 在客户端「设置 → 连接」导入公开配置，从头像菜单[登录](../../docs/development/local-servers.md#图形登录)。 |
| 管理服务器 | 管理员打开「用户 → [服务器管理](../../docs/development/local-servers.md#远程管理与受信部署计划)」。 |
| 排查服务异常 | 查看[运行日志](../../docs/development/local-servers.md#运行日志与服务恢复)，核对故障码及启动配置。 |
| 配置账号与邮件 | `./ekdys-server setup --help` · [私密终端设置](../../docs/development/private-setup.md) |
| 签名安装与更新 | `./ekdys-server update --help` · [更新步骤](../../docs/development/updates.md#使用) |
