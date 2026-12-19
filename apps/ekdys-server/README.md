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

归档包含四个原生程序和校验清单。保留同一目录结构，macOS、Linux 和 Windows WSL 2 均可直接运行内置向导，无需安装 Python 或下载仓库脚本。

```sh
mkdir -m 700 ekdys-server && tar -xzf "$archive" -C ekdys-server
cd ekdys-server
./ekdys-server setup
```

按需选择只创建管理员、创建管理员并配置发信邮箱，或测试已有邮箱。首次创建时填写一个尚不存在的部署目录，独立保管终端交付的密钥、密码和收据。 [账号和邮件配置向导](../../docs/development/private-setup.md)

### 3. 启动服务

按示例准备 TLS、启动配置和服务端插件。 [启动配置示例](../../docs/development/local-servers.md#标准服务端启动配置) · [插件部署](../../plugins/README.md)

设置配置文件的绝对路径 `startup_file` 和独立核对的 `startup_sha256`。配置省略 `bindAddress` 时，默认只监听系统选出的 RFC 1918 私网 IPv4 地址；需要固定其他接口时，在受信配置中指定该地址。TLS 证书须包含对应 IP SAN。

```sh
./ekdys-server --serve-config "$startup_file" "$startup_sha256"
```

## 常用操作

| 任务 | 入口 |
| --- | --- |
| 查看版本、架构和构建类型 | `./ekdys-server update build-info` |
| 查看启动选项 | `./ekdys-server --help` |
| 登录与管理 | 在客户端「用户」导入公开连接配置后登录。[图形登录](../../docs/development/local-servers.md#图形登录) · [服务器管理](../../docs/development/local-servers.md#远程管理与受信部署计划) |
| 查看与清理日志 | 管理员进入「用户 → 服务器管理 → 运行日志」，默认自动跟随最新记录。翻阅历史时暂停，回到顶部或点击播放按钮继续。可组合日期、级别和关键词筛选，输入 `#2.14` 精确查找事件。清理时核对跨页匹配总数。 |
| 调整日志用量 | `./ekdys-server --help-accounts` 查看参数。在 `--serve-admin` 的密码、邮箱选项之后和公告等选项之前加入 `--log-pages 1024`，重启管理服务生效。 |
| 应用服务异常停止 | 在「服务器管理」核对故障码，在「运行日志」按 `service-exit` 查找对应代次。确认当前配置和账号目录后点击「启动应用服务」。如出现 `account_directory_selection_unknown`，先由部署者核实目录修订及摘要、重新选定启动计划。原代次的待执行维护计划会失效。 |
| 配置账号与邮件 | `./ekdys-server setup --help` · [私密终端设置](../../docs/development/private-setup.md) |
| 签名安装与更新 | `./ekdys-server update --help` · [更新步骤](../../docs/development/updates.md#使用) |

管理服务在管理员密文文件旁创建同名的 `.logs` 私有目录。默认保留最近 512 个加密分段，写满时文件内容合计约 4 MiB，实际磁盘占用还包括文件系统开销。分段数接受正整数。调小上限后，管理服务写入启动记录时会从最旧的分段开始轮转。已轮转的记录无法恢复。
