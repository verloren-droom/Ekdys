# Ekdys 客户端

<img src="assets/brand/logo.svg" alt="Ekdys" width="72" height="72">

客户端使用 Flutter 构建。CLI 和 Rust 宿主负责账号连接、权限与插件执行。

| 任务 | 操作 |
| --- | --- |
| 安装与启用 | 在「插件 → 添加插件」选择包并确认来源。首次启用默认勾选必需权限，核对用途与范围后点击「确认并启用」。 [安装来源](../../plugins/README.md#安装插件) |
| 管理权限 | 从插件菜单打开「插件权限」修改或撤销。系统安全存储可用时可记住同一部署、账号及包的决定；保存失败会显示诊断码。 [权限与工作区](../../docs/contracts/host/client-ui.md#管理页工作区与外壳贡献) |
| 查看存储 | 插件菜单的「存储」列出插件包、数据、缓存及总计。先关闭本地工作区。删除数据需要确认，清空缓存会丢弃更新候选。 |
| 登录与资料 | macOS 和 Android 在「设置 → 连接」的「服务器」行导入可信配置，再从头像菜单登录。普通账号可在「用户」修改昵称、选取 PNG、GIF 或 JPEG 头像并进行圆形裁剪。 [账号操作](#服务器与账号) |
| 使用设备 | 根据前台提示授予系统许可，CLI 在执行与交付时复核插件权限。 [设备与平台支持](../../docs/clients/platforms.md#插件设备操作) |

## 界面与按需依赖

点击页首面包屑可返回上级。界面按窗口尺寸切换侧栏和底栏，未显示的入口可从头像菜单打开。

在插件管理中搜索、启停、卸载或调整权限。打开已停用的插件时，点「去启用」可定位该插件。 [工作区与导航](../../docs/contracts/host/client-ui.md#管理页工作区与外壳贡献)

客户端默认跟随系统语言，设置中可固定为简体中文或 English，切回跟随系统后立即生效。[界面语言](../../docs/contracts/host/client-ui.md#界面语言)

新增语言时，在 [i18n 目录](i18n/en/settings.json) 中按已有分组添加一个语言目录，并在 `settings.json` 中填写该语言的 `languageName` 自称。客户端准备、检查和构建会在源文件变化时自动更新 [Dart 文案](lib/l10n/messages.g.dart)。生成文件随源码提交，普通 Flutter 构建可直接使用。只有译文编译需要项目指定的 Node，无需额外安装 npm 包。工作区检查会重新核对生成结果。

构建使用锁定的 Flutter 3.50.1、Dart 3.14.0 和 `material_ui` 1.11.1。

在「设置 → 外观」导入 `theme.json` 或 ZIP，可从列表切换或删除闲置自定义主题。 [格式与样例](themes/README.md)

宽屏可拖动侧栏边缘调整宽度。长按插件入口，可拖动排序或分组。

macOS 可长按不同插件导航项并逐个拖离导航栏，每个插件各占一个窗口。关闭子窗口后，该入口回到主窗口的原位置。

从「插件 → 添加插件」安装文件或 GitHub 上的插件。macOS 和 Linux 支持目录及归档，Android 支持归档。 [安装来源和摘要校验](../../docs/contracts/host/package-sources.md#图形客户端安装)

从源码试用时，用同一源码快照构建客户端和插件包。 [配套构建](../../plugins/README.md#安装插件)

## 服务器与账号

在「设置 → 连接」导入部署方提供的服务器配置，然后从头像菜单登录。服务端认证决定账号角色。 [账号连接说明](../../docs/contracts/host/client-ui.md#服务器配置与登录)

注册时按提示完成审批和邮件验证。已绑定邮箱的账号可在登录窗口选择「忘记密码」。 [注册与找回](../../docs/development/local-servers.md#远端注册找回与换邮箱)

登录后，从头像进入「用户」查看资料与公告、切换账号或退出。更改密码后需重新登录。 [账号凭据](../../docs/contracts/host/accounts.md#注册审批)

管理员可在「用户 → 服务器管理」管理应用服务、插件、注册审批、公告及邮件配置。跨机器管理使用双向 TLS CLI。 [服务器管理与部署计划](../../docs/development/local-servers.md#远程管理与受信部署计划)

账号型插件使用前需授权，客户端包须与服务器选定的摘要一致。 [插件会话](../../docs/contracts/host/accounts.md#同一账号连接中的插件会话)

## 文件拖放与托盘

macOS 支持将主题或服务器配置拖到对应的导入按钮。

系统托盘可打开应用窗口、插件、设置和账号菜单。在 macOS，从托盘重新打开窗口可接回仍在运行的 CLI。 [托盘行为](../../docs/contracts/host/client-ui.md#系统托盘)

在系统设置管理 Ekdys 的通知许可，在「插件权限」管理插件通知。

## 键盘快捷键

在「设置 → 通用 → 键盘快捷键」编辑、清除或恢复默认组合。

| 操作 | 默认组合 |
| --- | --- |
| 插件管理 | 主修饰键 + 1 |
| 当前插件工作区 | 主修饰键 + 2 |
| 设置 | 主修饰键 + 逗号 |
| 账号 | 主修饰键 + Shift + A |
| 展开或收起侧栏 | 主修饰键 + B |

macOS 和 iOS 用 Command，其他平台用 Ctrl。五个安装端都在系统报告键盘可用时显示快捷键设置。拔掉最后一个键盘会收起已打开的设置，重新连接后可继续使用已保存的键位。

## 应用设置

Windows 和 macOS 13 及以上可在「设置 → 通用」开启自启动。 [开机自启动](../../docs/contracts/host/client-ui.md#开机自启动)

支持防窥的平台可在「设置 → 隐私」开启防窥模式。 [平台行为](../../docs/contracts/host/client-ui.md#服务器配置与登录)

在「设置 → 关于」检查客户端更新。点进度条可查看下载量、速度及暂停、继续和取消。Android 选择「下载并安装」后在系统确认。桌面选择「准备更新」，归档会交给系统处理，随后手动替换。

随包 CLI 显示版本号，随客户端整包更新。 [独立 CLI 和服务端更新](../../docs/development/updates.md)

## 签名与本机加密存储

应用标识为 `com.benfach.ekdys.client`。Apple 描述文件须与此标识匹配。

macOS 和 Android 分别使用 Data Protection Keychain 与 Android Keystore 保存登录恢复凭据。 [本机数据保护](../../docs/security/data-protection.md#安装客户端保护)

| 平台 | 本机密钥保管及签名准备 |
| --- | --- |
| macOS | 在 Apple Developer 团队为 `com.benfach.ekdys.client` 注册 App ID。用证书绑定的私钥和同一 App ID 的 macOS 描述文件签名。Apple Development 可做开发验证。站外发布使用 Developer ID Application，并完成适用的 Hardened Runtime、公证和发布验收。 |
| iOS | Xcode 从仓库固定的 Rust 工具链构建并静态链接服务器配置入口。真机使用 `aarch64-apple-ios`，Apple Silicon 模拟器使用 `aarch64-apple-ios-sim`，Intel 模拟器使用 `x86_64-apple-ios`。直接在 Xcode 构建前用 `rustup target add` 安装对应目标。在 Xcode 为 `com.benfach.ekdys.client` 选择 Team 和描述文件。真机开发使用 Apple Development，TestFlight 和 App Store 使用 Apple Distribution 或 Xcode 管理的分发签名。第三方插件运行宿主另行验收。 |
| Android | 已签名测试包可验证 Android Keystore。正式分发先确定自管 APK 或 Google Play App Signing，再生成对应密钥。Play 上传密钥用于发布流程，设备用安装包的签名身份验证同包更新。 |
| Windows | 本机密钥可使用用户范围 DPAPI。正式安装包使用受信代码签名或 Microsoft Store 的签名流程。当前本机聊天缓存的密钥适配待验收。 |
| Linux | 桌面本机密钥可使用 Secret Service。发行版仓库和安装包按目标渠道独立签名，检查凭据服务缺失或锁定时的行为。当前本机聊天缓存的密钥适配待验收。 |

### macOS 签名归档

从仓库根目录执行以下命令。`--identity` 优先使用 `security find-identity` 列出的指纹，钥匙串中同名的证书也能准确选择。`--output` 指向新目录。脚本按锁文件准备依赖，构建并签名 Ekdys、CLI 和 worker，挂载 DMG 核验后生成 `SHA256SUMS` 和 `package.json`。

站外分发用 `distribution`。准备 **Developer ID Application** 身份、与它及 Ekdys App ID 匹配的 **Developer ID** 描述文件，并通过 `notarytool store-credentials` 把 Apple 公证凭据存入钥匙串。交互输入应用专用密码。

```sh
security find-identity -v -p codesigning
xcrun notarytool store-credentials Ekdys-Notary \
  --apple-id YOUR_APPLE_ID --team-id YOUR_TEAM_ID

python3 -m scripts.build.macos_signed distribution \
  --flutter /path/to/flutter/bin/flutter \
  --identity DEVELOPER_ID_SHA1 \
  --profile /path/to/Ekdys-DeveloperID.provisionprofile \
  --notary-profile Ekdys-Notary \
  --output .cache/ekdys-distribution
```

站外分发包启用 Hardened Runtime 和安全时间戳。脚本将应用提交给 Apple 公证，装订票据后核验 DMG 内应用的签名、票据和 Gatekeeper 资格。离线依赖缓存可用 `--pub-cache DIR --offline`，时间戳和公证仍需网络。 [GitHub Actions 签名机构建](../../docs/development/updates.md#macos-正式构建自动化) · [Apple 的公证工作流](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow)

本机验证可选 `development`，传入 Apple Development 证书指纹。添加匹配证书和 App ID 的 `--profile /path/to/Ekdys.provisionprofile` 后，可继续验收跨重启的钥匙串登录恢复。

直接从 Xcode 构建时，个人签名可在 `macos/Runner/Configs/LocalSigning.xcconfig` 设置 `DEVELOPMENT_TEAM` 和 `CODE_SIGN_IDENTITY[sdk=macosx*] = Apple Development`。该文件属于本机配置，Git 会忽略它。

### Android 签名

直接分发使用 `scripts.build.android_signed`。它构建 ARM64 Release 候选，沿用 Flutter 的 AOT、图标裁剪和 Android Release 资源缩减，在 Gradle 构建后对齐 APK，再用发行密钥签名。脚本验证证书 SHA-256、签名方案、包名、版本、架构、16 KiB 原生库页对齐和内置运行时摘要。通过后输出 APK、`SHA256SUMS` 和 `package.json`。

已有正式 APK 时，使用原发行密钥以支持覆盖更新。首次发布可在仓库外创建 PKCS#12 密钥库，交互输入密码并备份密钥库。构建脚本支持专用终端输入密码，自动化用 `--password-stdin` 从私密管道读取。

```sh
keytool -genkeypair -storetype PKCS12 -keystore /private/path/ekdys-release.p12 \
  -alias ekdys-release -keyalg RSA -keysize 3072 -validity 10000
keytool -list -v -storetype PKCS12 -keystore /private/path/ekdys-release.p12 \
  -alias ekdys-release

python3 -m scripts.build.android_signed \
  --flutter /path/to/flutter/bin/flutter \
  --ndk "$ANDROID_HOME/ndk/28.2.13676358" \
  --build-tools "$ANDROID_HOME/build-tools/36.0.0" \
  --keystore /private/path/ekdys-release.p12 \
  --alias ekdys-release \
  --certificate-sha256 EXPECTED_CERT_SHA256 \
  --output .cache/ekdys-android-release
```

`EXPECTED_CERT_SHA256` 使用可信备份中记录的发行证书指纹。首次发布可从刚创建的发行证书核对并记录。以前安装的 debug 签名包与正式 APK 的签名不同，Android 会拒绝直接覆盖。此入口产出用于侧载和项目下载渠道的 APK。Google Play 的 AAB 与 Play App Signing 使用独立发布流程。 [GitHub Actions 签名机构建](../../docs/development/updates.md#android-正式构建自动化)

## 移动端开屏

iOS 和 Android 12 及以上使用石巢标志开屏动画，较早的 Android 版本显示静态标志。iOS 开启「减少动态效果」时显示静态标志。桌面直接打开主窗口。

## 构建与检查

从仓库根目录执行，并指定 Flutter 路径。

```sh
python3 -m scripts.checks.client prepare --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client check --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client ui --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client native --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client performance --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client build --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client android --flutter /path/to/flutter/bin/flutter --ndk /path/to/android/ndk
```

已有官方 Pub 离线缓存可加 `--pub-cache DIR --offline`。用 `ui` 检查界面，用 `check` 运行完整客户端检查。

`native` 在 macOS 验证实际窗口和插件交互。运行 `native` 或 `performance` 后，用 `build` 恢复产品产物。

客户端版本与构建号取自 `pubspec.yaml`。Android 的 `versionCode` 至少为 1。`assets/build-info.json` 由构建生成。 [客户端 CI](../../.github/workflows/client.yml)

`performance` 测量启动、输入、滚动和资源占用。 [验证规范](../../docs/development/verification.md)

macOS 产物位于 `apps/ekdys-client/build/macos/Build/Products/Release/Ekdys.app`，报告位于 `.cache/client-checks/`。 [签名配置](#macos-签名归档)

macOS、Linux 和 Android arm64 从应用位置查找随包 CLI。iOS 本地第三方插件宿主待接入。 [平台矩阵](../../docs/clients/platforms.md)

## 代码与支持范围

| 位置 | 职责 |
| --- | --- |
| lib/app.dart、lib/strings.dart | 共享外壳与类型化文案访问 |
| lib/account/、lib/navigation/ | 账号呈现数据、页面路由和导航状态 |
| lib/widgets/ | 菜单、拖放、页面布局等共享控件 |
| lib/widgets/account/ | 用户资料、头像、账号切换和公告列表 |
| lib/widgets/navigation/ | 侧栏、底栏、分组、角标和状态栏 |
| lib/widgets/settings/ | 设置页及外观、快捷键和版本面板 |
| lib/widgets/plugins/ | 本地插件安装、权限、管理及共用的包信息、缓存与更新弹窗 |
| lib/widgets/server/ | 服务器配置与管理、操作计划、公告和审批 |
| lib/widgets/workspace/ | 插件工作区、分页和列表、消息展示、输入与对话框 |
| i18n/、lib/l10n/、lib/strings.dart | 分组译文、语言匹配、类型化文案与呈现规则。默认跟随系统，可固定语言。宿主与插件各自管理译文 |
| lib/theme/ | 主题渲染、名称和样式校验、JSON／ZIP 有界导入、图片存储及默认／当前主题保护 |
| lib/updates/ | 客户端与 CLI 更新协调、发布资产下载及本地暂存 |
| lib/desktop_tray.dart、各桌面runner的desktop_tray | 共享托盘菜单与平台薄适配，不接管业务权威 |
| lib/build_info.dart | 读取构建身份与随包 CLI 版本 |
| lib/bridge/ | 应用级CLI连接、有界帧、呈现解析及失效处理 |
| ../ekdys-cli/src/gui.rs、gui/channel.rs | 精确包准入、Host／WidgetSession组装及专属匿名通道 |
| macos/Runner/MainFlutterWindow.swift | 系统目录与归档选择、限定文件的只读传输及访问回收 |
| test/、test/journeys/ | 界面与真实进程回归，以及独立原生与性能验证入口 |
| android、ios、linux、macos、windows | Flutter平台runner；存在目录不等于该平台已验收 |

macOS arm64 已验证 Flutter 窗口和账号进程，Android arm64 已在参考真机验证插件安装和本地账号会话。 [实施进度](../../docs/development/progress.md)

测试资源位于 `tests/fixtures/`，主题样例位于 `themes/`。 [构建与发布](../../docs/development/updates.md#flutter-客户端构建与发布)
