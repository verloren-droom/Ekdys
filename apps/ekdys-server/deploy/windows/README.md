# 在 Windows 上部署 Ekdys Server

使用 Windows x64、WSL 2 和 Ubuntu 24.04。

1. 在管理员 PowerShell 安装 Ubuntu，按提示重启并完成首次初始化。

   ```powershell
   wsl --install -d Ubuntu-24.04
   wsl --list --verbose
   ```

   确认 Ubuntu-24.04 的 VERSION 为 2。

2. 下载 Linux x64 的 `ekdys-server-<版本>-linux-x64.tar.gz` 和 `server.json`。在 Ubuntu 终端按同一套流程校验、解压和启动。把程序、配置和数据放在 Ubuntu 文件系统内。 [服务端快速部署](../../README.md#快速部署)
