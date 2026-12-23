# 仓库工具

在仓库根目录运行以下命令。使用 Python 3.12 或更新版本，各命令的参数和适用平台可通过 `--help` 及关联指南查阅。

| 目录 | 用途 |
| --- | --- |
| `checks/` | 工作区、文档、客户端、账号、存储和更新验证 |
| `build/` | CI 依赖准备、客户端与原生运行时构建、插件归档、SQLCipher 和媒体组件构建 |
| `release/` | 原生发行候选、签名附件和客户端预览产物的核对与发布 |
| `benchmarks/` | Worker、控件和服务端混合负载测量 |
| `ekdys_tools/` | 命令共用的工具链、进程回收、采样、校验和合成服务支持 |
| `tests/` | Python 工具回归与专用测试夹具 |

## 检查

| 任务 | 命令 |
| --- | --- |
| 工作区完整检查 | `python3 -m scripts.checks.workspace` |
| 必需文档、本地链接、标题锚点及 README 徽章和图片 | `python3 -m scripts.checks.docs` |
| 查看当前用户的服务端和 CLI 进程角色（macOS、Linux） | `python3 -m scripts.checks.process_roles` |
| 声明测试环境 | `python3 -m scripts.checks.availability --help` · [开发验收材料](../docs/development/external-inputs.md) |
| Python 工具回归 | `python3 -W error::ResourceWarning -m unittest discover -s scripts/tests -t .` |
| 客户端构建与验证 | `python3 -m scripts.checks.client --help` · [客户端指南](../apps/ekdys-client/README.md#构建与检查) |
| 原生存储 | `python3 -m scripts.checks.product_storage --help` · [原生依赖与验收](../docs/development/verification.md) |
| 执行与容量测量 | `python3 -m scripts.benchmarks.execution --help` · `python3 -m scripts.benchmarks.capacity --help` · [性能基线](../docs/development/verification.md#性能基线) |
| 默认局域网下的双会话性能 | `python3 -m scripts.benchmarks.server_lan --help` · [局域网会话测量](../docs/development/verification.md#局域网会话测量) |

工作区检查的插件验证阶段构建 SDK 和 TypeScript 夹具，用同一批产物运行接口与处理器测试，再执行第一方插件的构建和随包测试。使用自定义 `CARGO_TARGET_DIR` 时，Rust 构建和集成测试使用同一个目标目录。相对路径从仓库根目录解析。

GitHub 明确报告托管构建机容量不足且失败任务均未启动时，[自动重试](../.github/workflows/retry-capacity.yml) 仅重跑当前默认分支提交的未启动任务。仓库变量 `EKDYS_RUNNER_RETRIES` 默认为 2，设为 0 可关闭。

## 构建与部署

| 任务 | 命令 |
| --- | --- |
| 在 CI 构建客户端 | `python3 -m scripts.build.client_ci --help` · [构建与发布](../docs/development/updates.md#flutter-客户端构建与发布) |
| 构建 macOS 签名归档 | `python3 -m scripts.build.macos_signed --help` · [macOS 签名归档](../docs/development/updates.md#macos-签名归档) |
| 构建 Android 正式签名 APK | `python3 -m scripts.build.android_signed --help` · [Android 签名](../docs/development/updates.md#android-签名) |
| 核对客户端预览产物 | `python3 -m scripts.release.stage_client_preview --help` |
| 准备原生发行候选 | `python3 -m scripts.build.native_release --help` · [原生更新与发行](../docs/development/updates.md) |
| 打包插件开发 SDK | `npm --prefix sdk/ts run package -- --output .cache/plugin-sdk` |
| 独立验证 SDK 安装、双端构建和预览 | `python3 -m scripts.checks.plugin_sdk .cache/plugin-sdk/*.tgz` |
| 打包插件并输出安装摘要 | `node sdk/ts/dist/ekdys-plugin.mjs pack SOURCE OUTPUT` · [构建插件包归档](../docs/plugins/system.md#构建插件包归档) |
| 导出客户端、CLI 和服务端图标 | `python3 -m scripts.build.logos` · [图标源文件及工具](../assets/logos/README.md) |
| 构建或核对媒体组件 | `python3 -m scripts.build.media --help` · [媒体构建指南](../docs/development/media.md) |

客户端检查日志、包体清单和原生截图写入 `.cache/client-checks/`。媒体发行归档包含独立的 `build/media.py` 和所需模块，解包后可在仓库外使用。服务端部署使用[内置向导](../docs/development/private-setup.md)。
