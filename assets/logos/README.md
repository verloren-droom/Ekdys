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
