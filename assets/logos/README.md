# 项目标志

| 客户端 | 命令行 | 服务端 |
| --- | --- | --- |
| <img src="../../apps/ekdys-client/assets/brand/logo.svg" alt="Ekdys 石巢" width="80"> | <img src="../../apps/ekdys-cli/assets/logo.svg" alt="Ekdys CLI" width="80"> | <img src="../../apps/ekdys-server/assets/logo.svg" alt="Ekdys Server" width="80"> |
| [应用源文件](../../apps/ekdys-client/assets/brand/logo.svg) | [CLI 源文件](../../apps/ekdys-cli/assets/logo.svg) | [服务端源文件](../../apps/ekdys-server/assets/logo.svg) · [ICO](../../apps/ekdys-server/assets/logo.ico) |

各应用维护自己的 SVG 源文件。修改源文件后，在仓库根目录运行以下命令，重新导出平台启动图标、托盘图标和界面图像。普通构建直接使用已导出的资源。

```sh
python3 -m venv .cache/logo-tools
.cache/logo-tools/bin/python -m pip install resvg-py==0.5.0 Pillow==13.0.0
.cache/logo-tools/bin/python -m scripts.build.logos
```

移动端开屏的静态标志从客户端 SVG 导出。Android 矢量轮廓、iOS 分层图像及两端的浅色和深色配色由同一命令生成。动画仍由各系统的开屏入口播放。只更新开屏静态资源可用 `--splash-only`，仅核对生成结果可用 `--check-splash`。这两个选项只依赖 Python 标准库。[客户端开屏](../../apps/ekdys-client/README.md#移动端开屏)
