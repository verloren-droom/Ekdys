# Ekdys 客户端

<img src="assets/brand/logo.svg" alt="Ekdys" width="72" height="72">

[下载客户端](https://github.com/verloren-droom/Ekdys/releases/latest) · [平台支持](../../docs/clients/platforms.md#客户端目标矩阵) · [构建与检查](#构建与检查)

## 常用操作

| 任务 | 入口 |
| --- | --- |
| 安装插件 | 在「插件 → 添加插件」选择[安装来源](../../plugins/README.md#安装插件)，核对权限后启用。 |
| 管理插件 | 打开插件菜单，调整权限、查看存储或检查更新。 |
| 连接服务器 | 在「设置 → 连接」导入[服务器配置](../../docs/contracts/host/client-ui.md#服务器配置与登录)，从头像菜单登录或注册。 |
| 管理账号 | 在「用户」修改资料或切换账号。管理员可进入[服务器管理](../../docs/development/local-servers.md#远程管理与受信部署计划)。 |
| 编辑主题 | 在「设置 → 外观」点击「自定义主题」右侧的齿轮。[主题示例与分享](themes/README.md) |
| 切换语言 | 在「设置 → 通用」选择界面语言，默认跟随系统。 |
| 调整导航 | 拖动侧栏边缘调宽度，长按入口排序或分组。在支持的桌面端可拖出插件，打开独立窗口。 |
| 更新客户端 | 打开「设置 → 关于 → 检查更新」。 |

## 键盘快捷键

在「设置 → 通用 → 键盘快捷键」编辑、清除或恢复默认组合。

| 操作 | 默认组合 |
| --- | --- |
| 插件管理 | 主修饰键 + 1 |
| 当前插件工作区 | 主修饰键 + 2 |
| 设置 | 主修饰键 + 逗号 |
| 账号 | 主修饰键 + Shift + A |
| 展开或收起侧栏 | 主修饰键 + B |

主修饰键在 macOS 和 iOS 上为 Command，其他平台为 Ctrl。连接键盘后显示快捷键设置，断开后保留键位。

## 移动端开屏

iOS 和 Android 12 及以上使用石巢标志开屏动画，较早的 Android 版本显示静态标志。iOS 开启「减少动态效果」时显示静态标志。桌面直接打开主窗口。

## 构建与检查

从仓库根目录运行。项目固定 Flutter 3.50.1 和 Dart 3.14.0，Rust 版本见 [rust-toolchain.toml](../../rust-toolchain.toml)。

```sh
python3 -m scripts.checks.client prepare --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client check --flutter /path/to/flutter/bin/flutter
```

将第二条命令的 `check` 替换为所需模式。已有离线缓存时可加 `--pub-cache DIR --offline`。

| 模式 | 用途 |
| --- | --- |
| `check`、`ui` | 完整客户端检查或仅检查界面。加 `--chat-package plugins/chat-ts/dist/client` 可测试已构建的聊天包。 |
| `build` | 生成 macOS 应用，位于 `apps/ekdys-client/build/macos/Build/Products/Release/Ekdys.app`。 |
| `native`、`performance` | 在 macOS 验证实际窗口和插件，或测量启动、输入、滚动和资源占用。结束后用 `build` 恢复产品构建。 |
| `android` | 构建 Android ARM64 APK，需传入 `--ndk /path/to/android/ndk`。 |

检查报告保存在 `.cache/client-checks/`。[客户端 CI](../../.github/workflows/client.yml) · [构建与发布](../../docs/development/updates.md#flutter-客户端构建与发布)

iOS 直接用 Xcode 构建时，用 `rustup target add` 安装真机目标 `aarch64-apple-ios` 或模拟器目标 `aarch64-apple-ios-sim`（Intel 使用 `x86_64-apple-ios`）。签名使用与 `com.benfach.ekdys.client` 匹配的团队和描述文件。[签名指南](../../docs/development/updates.md#正式签名材料与接入点)

## 添加界面语言

按 [英文目录](i18n/en/settings.json) 的分组在 `i18n/<语言标签>/` 添加译文，在 `settings.json` 写入语言自称 `languageName`。准备、检查和构建会用项目指定的 Node 自动检查文案并更新 [Dart 文案](lib/l10n/messages.g.dart)。将源文件与生成文件一起提交。[语言规则](../../docs/contracts/host/client-ui.md#界面语言) · [插件多语言](../../sdk/ts/GUIDE.md#多语言)
