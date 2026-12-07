# 在 Windows 上部署 Ekdys Server

使用 Windows x64、WSL 2 和 Ubuntu 24.04。ZIP 内含 Linux x64 Reference 构建。

1. 在管理员 PowerShell 安装 Ubuntu，按提示重启并完成首次初始化。

   ```powershell
   wsl --install -d Ubuntu-24.04
   wsl --list --verbose
   ```

   确认 Ubuntu-24.04 的 VERSION 为 2。

2. 在 Windows 解压 ZIP。在 Ubuntu 终端进入解压目录（例如 `/mnt/c/Users/<用户名>/Downloads/<解压目录>`），校验并将程序解压到 Ubuntu 的主目录。

   ```sh
   sha256sum -c SHA256SUMS &&
     mkdir -m 700 "$HOME/ekdys-server" &&
     tar -xzf ekdys-server-*-linux-x64.tar.gz -C "$HOME/ekdys-server"
   ```

3. 在 Ubuntu 查看构建信息，并按服务端指南准备 TLS、启动配置和插件。把配置与数据放在 Ubuntu 文件系统内。 [服务端启动指南](https://github.com/verloren-droom/Ekdys/blob/main/apps/ekdys-server/README.md#启动服务)

   ```sh
   cd "$HOME/ekdys-server"
   ./ekdys-server update build-info
   ```
