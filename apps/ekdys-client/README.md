# Ekdys 客户端

<img src="assets/brand/logo.svg" alt="Ekdys" width="72" height="72">

Flutter 原生呈现的轻量客户端。GUI 负责图形输入、布局、语言、主题和临时显示副本。CLI 和 Rust 宿主负责账号连接、权限与受控执行。有服务端时，服务端是业务数据与访问裁决的权威。

| 任务 | 操作 |
| --- | --- |
| 安装与启用 | 在「插件 → 添加插件」选择包并确认来源。首次启用默认勾选必需权限，核对用途与范围后点击「确认并启用」。 [安装来源](../../plugins/README.md#安装插件) |
| 管理权限 | 从插件菜单打开「插件权限」修改或撤销。系统安全存储可用时可记住同一部署、账号及包的决定；保存失败会显示诊断码。 [权限与工作区](../../docs/contracts/host/client-ui.md#管理页工作区与外壳贡献) |
| 查看存储 | 插件菜单的「存储」列出插件包、数据、缓存及总计。先关闭本地工作区。删除数据需要确认，清空缓存会丢弃更新候选。 |
| 登录与资料 | macOS 和 Android 在「设置 → 连接」的「服务器」行导入可信配置，再从头像菜单登录。普通账号可在「用户」修改昵称、选取 PNG、GIF 或 JPEG 头像并进行圆形裁剪。 [账号操作](#服务器与账号) |
| 使用设备 | 根据前台提示授予系统许可，CLI 在执行与交付时复核插件权限。 [设备与平台支持](../../docs/clients/platforms.md#插件设备操作) |

## 界面与按需依赖

有明确上级的页面在主窗口顶部显示面包屑，例如「用户 › 服务器管理 › 用户管理 › 注册审批」。点击任一上级标题可直接返回。空间不足时优先显示当前页，可横向拖动查看更早的层级。设置、插件管理等顶层页面显示独立标题。

同一套界面按可用宽高选择侧栏或底栏。小于 760 逻辑像素使用带顶部细分割线的底栏，按钮采用上图标／下标题。侧栏默认在宽度至少 1040 且高度至少 480 逻辑像素时显示标题，其余侧栏布局默认使用图标。两种布局均固定头像，优先排放插件入口，溢出的内置按钮收入头像菜单，沿用导航图标与主题图片。插件入口较多时可滚动。入口标题单行截断，完整标题用于提示和辅助功能。

插件管理可搜索已安装包，并提供安装、启用、禁用、卸载和权限查看。通过精确准入校验且兼容当前图形运行时的包，可在清单中声明一个导航入口。从导航栏或管理页打开已停用插件时，工作区显示「插件未启用」。点「去启用」打开主窗口的插件管理，列表按原顺序显示，自动滚动定位并高亮该插件。打开该插件的开关后，按提示选择所需权限。独立工作区窗口会保留，启用后在原窗口显示内容。插件标志由各自的安装包提供。缺少图标时使用标题的首个有效可见字素，以加粗居中的文字和空心圆环呈现。

语言从设置的下拉菜单切换，当前提供简体中文和 English。语言、主题模式、侧栏宽度及导航与状态栏排序使用本地外观偏好。宿主翻译见[界面语言契约](../../docs/contracts/host/client-ui.md#界面语言)，插件文案由插件维护。

客户端使用锁定的 Flutter 3.50.1、Dart 3.14.0 及官方 `material_ui` 1.11.1。打开插件后通过本地运行时 CLI 接收有界视图，CLI 按需启动 worker 执行。账号和管理员操作分别沿各自的加密桥接执行。

Release 构建用 AOT 和 tree shaking 裁剪不可达的 Dart 代码与未使用的 Material 图标。Flutter 会打包 `pubspec.yaml` 声明的资源，因此通过资源声明控制图片和语言文件的范围。macOS 打包保留目标架构，在签名前移除 Swift 主程序的本地符号，并检查包内的调试文件、Dart 源文件和测试产物。引擎、动态加载的资源、CLI、worker、隐私清单和许可证随应用保留。

宽屏主窗口和插件子窗口的底部状态栏从左侧显示当前插件声明的控件。折叠按钮固定在插件区左端，控件在其右侧横向滚动。长按插件控件后拖到同组的另一个控件可排序，回到原控件松开可打开菜单。顺序按插件保存到本地偏好。宽屏可从插件菜单显示或隐藏插件注册的控件。右侧的云图标和上下行速率跟随当前插件；取得 CLI 指标前显示断开和占位符。窄屏保留底部导航。

「设置 → 外观」支持批量导入 `theme.json` 或带 PNG／JPEG 资源的 ZIP。下拉列表选择后直接应用。可从未使用的自定义主题右侧移除，经确认后生效。默认主题和当前主题受保护。主题只控制外观，名称为唯一必填项。字段、资源限制和样例见[主题说明](themes/README.md)。

宽屏下拖动侧栏右边缘可调整宽度，范围为 72–320 逻辑像素，达到 144 时显示按钮标题。松开后保存，重启恢复。

导航栏默认按安装先后显示已注册的插件入口，每个插件可声明一个入口。可在插件管理菜单隐藏或恢复入口。长按插件入口，拖到另一个插件按钮中央，输入组名并保存。长按组内插件，把它拖到菜单外的窗口区域并松开，入口会回到导航栏。拖到分组中央可直接加入。拖到按钮边缘可手动调整顺序。分组图标在叠层方框里显示组名首个可见字素。点组可选插件，也可编辑名称、移出成员或解散分组。置顶仍由长按后原位松开的菜单控制。宽屏侧栏和窄屏底栏共用本地保存的分组与排列。

macOS 可长按不同插件导航项并逐个拖离导航栏，每个插件各占一个窗口。关闭子窗口后，该入口回到主窗口的原位置。

从「插件 → 添加插件」选择来源。macOS 和 Linux 提供目录和归档选择器，Android 提供归档选择器。macOS 还可将目录或归档拖入插件管理区。GitHub 接受仓库地址或固定提交的插件目录链接。目录和 GitHub 来源可填写预期包 SHA-256；本地归档可粘贴同时含 `sha256` 和 `archiveSha256` 的 JSON。留空时，客户端要求确认后按实际内容记录摘要。CLI 记录实际包摘要并在启用前复核，运行权限单独确认。归档校验 JSON 和固定提交规则见[图形安装契约](../../docs/contracts/host/package-sources.md#图形客户端安装)。

从源码试用时，先完成客户端 Release 构建，再用同一源码快照生成插件包。客户端构建会重新编译、捆绑并签名 CLI 与 worker。 [插件安装与配套构建](../../plugins/README.md#安装插件)

## 服务器与账号

在「设置 → 连接」的「服务器」行点击「导入配置」，核对地址后确认保存。窄屏在「配置」左侧显示文件导入图标，与主题导入共用同一种样式。「配置」打开已展开的手动表单，底部提供「清除配置」和「关闭」。手动保存用于配置 HTTPS 健康检查，包含账号身份的配置由部署方提供。IPv4 字面地址和 localhost 可省去单独的连接 IP。点击「登录」时先检查当前账号入口。通过后才显示账号密码表单，失败时可进入设置核对配置。支持系统安全存储时可恢复仍有效的登录。普通账号和本机管理员使用同一份服务器配置及同一张登录表单，账号角色由服务端认证确定。管理操作复用当前管理员认证，变更操作仍须确认。设备证书准入与逐插件服务器覆盖由 CLI 提供。见[账号连接说明](../../docs/contracts/host/client-ui.md#服务器配置与登录)。

在登录窗口选择「注册」。服务器开启审批时，先点击「发送申请」。按钮随后显示「等待审批」，注册页自动查询。获批后按钮变为「发送验证码」。服务器关闭审批时直接显示「发送验证码」。发码受理后按钮显示剩余有效期。收到邮件后，输入八位验证码和两遍相同的密码，再点击「注册」。输错验证码时，可在服务端允许的次数内继续使用同一封邮件。[注册部署](../../docs/development/local-servers.md#远端注册找回与换邮箱)

登录后，宽屏点击头像直接打开「用户」。窄屏从头像菜单选择「用户」。用户页底部依次显示「切换账号」和「退出登录」。系统托盘的「用户」子菜单在登录后也提供这两项，未登录时提供「登录」。

已启用邮箱服务的普通账号可在登录表单选择「忘记密码」，输入绑定邮箱并使用邮件里的 16 位恢复码。普通账号已登录后，可在「用户」页选择「修改密码」并验证当前密码。找回和修改密码均由用户输入两遍相同的新密码。密码替换成功后，旧会话与恢复登录凭据失效，请用新密码重新登录。管理员凭据按独立部署流程恢复。[账号凭据契约](../../docs/contracts/host/accounts.md#注册审批)

用户页的「切换账号」可选择最近成功登录的账号、在当前服务器输入另一个账号，或导入另一份服务器配置。选择历史账号会预填登录名和服务器配置。应用本次运行中优先恢复仍有效的凭据，必要时再输入密码。新账号认证成功后才切换前台账号并释放旧工作区。取消或失败时保留原账号，重启应用只自动恢复最后选中的账号。

「用户」在主窗口显示头像、账号标识、邮箱和角色。普通账号可查阅已发给自己的服务器公告。macOS 和 Android 管理员经同一邮箱密码表单登录后，可在「用户 → 服务器管理」查看受管理的应用服务及其 CPU 和内存，进入用户管理、服务端插件管理和公告配置。进入服务器管理或服务端插件页时会读取当前状态，也可手动刷新。停止应用服务只影响受监督的应用进程，账号认证、审批和公告由内置服务处理。「用户管理 → 注册审批」可切换审批策略，通过「申请列表」按需读取注册申请。进入「验证码邮件」可编辑注册邮件的主题和正文，并用示例验证码预览。选择「恢复默认」后保存即可切换回默认文案。部署预设 SMTP 端点时，管理员可在「发信邮箱」更新邮箱和授权材料。服务器验证新发信配置后才保存。远程双向 TLS 管理使用 CLI。见[管理服务装配](../../docs/development/local-servers.md#远程管理与受信部署计划)。

服务端插件管理页列出已配置的应用和扩展并提供搜索。服务器用户管理支持按 ID 片段或完整邮箱查询。插件卡片菜单提供「关于」「检查更新」「存储」及运行中应用的「插件设置」。本地与服务端插件共用更新和存储弹窗。检查更新会读取插件声明的 GitHub 来源，可同时查看已准备的签名计划。服务端「存储」显示插件包大小、已打开的加密记录用量和磁盘缓存。停用插件后可确认删除该插件的数据。清空缓存可释放绑定连接的闲置内存。待发布计划由部署方在服务端准备精确准入的包与签名配置，管理员输入独立提供的计划 SHA-256。随后在和服务器重启共用的二次确认中核对全部包变更，选择直接发布，或添加操作公告后保存计划。卸载保留服务端数据。发布后可从服务器管理启动选定的应用。跨机器管理使用双向 TLS CLI。[受信部署计划](../../docs/development/local-servers.md#远程管理与受信部署计划)

账号型插件首次使用时按当前账号申请插件权限。客户端包摘要须与服务器的部署选择匹配。 [账号型插件会话](../../docs/contracts/host/accounts.md#同一账号连接中的插件会话)

## 文件拖放与托盘

macOS 可将单个 `theme.json`、主题 ZIP 或公开服务器配置 JSON 拖到各自的导入按钮。拖入窗口时会高亮匹配的按钮。两种入口共用原校验，服务器配置仍需确认保存。

桌面托盘提供「插件」「设置」「用户」「显示窗口」和「退出」。用户菜单随当前登录状态更新。活动插件可在托盘提供工作区入口，恢复时沿现有界面打开。语言和应用快捷键随设置更新。托盘是否可用由系统和桌面环境决定。

macOS 闲置时关闭主窗口会释放 Flutter 引擎，原生层保留完整托盘、本地 CLI 和有效账号连接。重开时界面接回仍在运行的 CLI。活动工作区会随界面隐藏，最小化保留界面。从托盘选择「退出」后清理账号连接和 CLI。[系统托盘契约](../../docs/contracts/host/client-ui.md#系统托盘)

macOS 和 Android 首次打开应用并获得焦点时会向系统申请通知许可。公告和待审提醒由系统投递，可在系统通知设置中管理。插件通知还需在「插件权限」中允许该插件发通知。系统通知显示通用提示，详情回到应用查看。[系统通知契约](../../docs/contracts/host/client-ui.md#服务器配置与登录)

## 键盘快捷键

在「设置 → 通用」的「键盘快捷键」行点击「编辑」。点击当前键位，再按新组合。每项可以单独清除，也可以恢复全部默认。保存时同时检查 Apple 和其他平台上的冲突。保存成功后键盘与托盘即时更新，本地偏好会在重启后恢复。主题只含外观字段，导入主题时拒绝 `shortcuts`。

| 操作 | 默认组合 |
| --- | --- |
| 插件管理 | 主修饰键 + 1 |
| 当前插件工作区 | 主修饰键 + 2 |
| 设置 | 主修饰键 + 逗号 |
| 账号 | 主修饰键 + Shift + A |
| 展开或收起侧栏 | 主修饰键 + B |

主修饰键在 macOS／iOS 为 Command，其他平台为 Ctrl。数字、英文字母和常见标点需要 Ctrl 或 Command／Meta。F1–F12 可以单独使用。快捷键只在应用内生效。Android／iOS 有实体键盘连接时显示编辑入口。

导航支持数字、圆点、刷新、重启、下载和通知角标；空间不足而收入头像菜单的内置项在头像上汇总提示，菜单仍保留单项提示。插件只提供自身当前视图的`badge`，管理页的「显示／隐藏导航角标」和「显示／隐藏导航入口」按当前可执行操作切换图标和标题，主题的`badges`配置显示格式、尺寸、宽度与配色。默认具体数字显示至999，超过显示999+；`compact`及主题上限可显示1k+、1w+等组合。

## 应用设置

设置分为「外观」「通用」「隐私」「连接」「关于」。空间充足时使用双列，窄屏或字号放大时按顺序单列滚动。账号与托盘入口均读取「连接」中的服务器配置。[服务器配置与登录](../../docs/contracts/host/client-ui.md#服务器配置与登录)

Windows 和 macOS 13 及以上可在「设置 → 通用」使用「开机自启动」开关，控制当前用户登录系统时是否打开 Ekdys。macOS 如提示从临时位置运行，请先移到「应用程序」并从那里重开。如果显示「待批准」，在系统设置的「登录项」中允许 Ekdys。[开机自启动契约](../../docs/contracts/host/client-ui.md#开机自启动)

支持防窥的平台在「设置 → 隐私」提供「防窥模式」。开关默认关闭，重启时恢复用户选择。各系统能保护的捕获方式见[客户端契约](../../docs/contracts/host/client-ui.md#服务器配置与登录)。

「设置 → 关于」分别显示客户端和随包 ekdys-cli 版本及各自的「检查更新」按钮。正式客户端检查稳定版本，预览客户端也检查后续预览。发现新版和适用安装包时，确认窗口显示 GitHub 发布说明、文件名和大小。查到同版且有安装包时，可以选择「下载当前版本」。下载卡片显示百分比和下载量，核对大小及 SHA-256 后通过系统对话框保存。

随包 CLI 通过客户端整包更新。独立 CLI 使用原生签名更新命令，其同版更新以签名记录的构建序号为准。已配置签名更新的部署可在「用户 → 服务器管理 → 服务端更新」执行检查和安装。 [客户端与 CLI 更新](../../docs/development/updates.md) · [托管服务端更新](../../docs/development/updates.md#管理员远程更新托管服务端)

设置和插件管理中的版本显示统一使用 `v` 前缀，例如 `v0.1.1`。检查更新、源码仓库与导入按钮采用相同的描边样式，空间不足时使用带提示的图标。版本区下方的「源码仓库」通过系统浏览器打开 Ekdys 的 GitHub 仓库。

## 签名与本机加密存储

应用显示名称为 Ekdys。macOS、iOS、Android 和 Linux 使用同一个应用标识 `com.benfach.ekdys.client`，Windows 使用同一任务栏应用标识。Apple 描述文件需匹配新 Bundle Identifier。已有 macOS 和 Android 测试版的配置、登录凭据和已安装插件仍位于原应用的本地存储。新版使用新应用的本地存储，可重新导入服务器配置并登录。

应用签名用于系统识别发布者和应用身份。应用加密密钥由设备上的安全存储保护，签名私钥留在发布环境。当前 macOS 和 Android 已分别通过 Data Protection Keychain 和 Android Keystore 保存登录恢复凭据。聊天附件目前使用工作区内存缓存。聊天记录、附件索引和文件接入可跨重启的本机存储时，分别使用受控加密记录库和分块加密文件，由 CLI 宿主按受信服务器、账号和插件命名空间绑定。系统供钥不可用时锁定相应本机副本。 [本机数据契约](../../docs/security/data-protection.md#安装客户端保护)

| 平台 | 本机密钥保管及签名准备 |
| --- | --- |
| macOS | 在 Apple Developer 团队为 `com.benfach.ekdys.client` 注册 App ID。用证书绑定的私钥和同一 App ID 的 macOS 描述文件签名。Apple Development 可做开发验证。站外发布使用 Developer ID Application，并完成适用的 Hardened Runtime、公证和发布验收。 |
| iOS | 在 Xcode 登录 Apple Developer 团队，为 `com.benfach.ekdys.client` 选择 Team 和匹配的描述文件。真机开发使用 Apple Development，TestFlight 和 App Store 使用 Apple Distribution 或 Xcode 管理的分发签名。当前第三方插件运行宿主另行验收。 |
| Android | 已签名测试包可验证 Android Keystore。正式分发先确定自管 APK 或 Google Play App Signing，再生成对应密钥。Play 上传密钥用于发布流程，设备用安装包的签名身份验证同包更新。 |
| Windows | 本机密钥可使用用户范围 DPAPI。正式安装包使用受信代码签名或 Microsoft Store 的签名流程。当前本机聊天缓存的密钥适配待验收。 |
| Linux | 桌面本机密钥可使用 Secret Service。发行版仓库和安装包按目标渠道独立签名，检查凭据服务缺失或锁定时的行为。当前本机聊天缓存的密钥适配待验收。 |

### macOS 签名归档

从仓库根目录执行以下命令。`--identity` 优先使用 `security find-identity` 列出的指纹，钥匙串中同名的证书也能准确选择。`--output` 指向新目录。脚本按锁文件准备依赖，构建并签名 Ekdys、CLI 和 worker，重新解压 ZIP 核对后生成 `SHA256SUMS` 和 `package.json`。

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

站外分发包启用 Hardened Runtime 和安全时间戳。脚本提交给 Apple 公证，保存提交回执，在获批后装订票据并对解压后的应用执行签名、票据与 Gatekeeper 检查。通过后才输出发布 ZIP。离线依赖缓存可用 `--pub-cache DIR --offline`，时间戳和公证仍需网络。 [GitHub Actions 签名机构建](../../docs/development/updates.md#macos-正式构建自动化) · [Apple 的公证工作流](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow)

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

## 构建与检查

从仓库根目录运行，显式指定Flutter工具，避免隐式下载／切换工具链：

```sh
python3 -m scripts.checks.client prepare --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client check --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client ui --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client native --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client performance --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client build --flutter /path/to/flutter/bin/flutter
python3 -m scripts.checks.client android --flutter /path/to/flutter/bin/flutter --ndk /path/to/android/ndk
```

已有官方 Pub 源的离线缓存时添加 `--pub-cache DIR --offline`。`prepare` 强制校验使用 `https://pub.dev` 的锁文件，CI 和本机使用同一依赖来源、版本及摘要。`ui` 针对界面修改复用已构建的 CLI／worker，运行 Dart 与 Flutter 回归，`check` 执行 Rust 格式／严格 Clippy、桥接测试、真实 CLI／worker 构建、Dart 格式／分析及 Flutter 界面／真实进程／帧协议回归和文档检查。原控件回归、核心和平台资格仍属于对应检查。

使用实际插件包的授权及工作区回归见对应的插件构建说明。 [插件目录](../../plugins/README.md)

`native` 在 macOS 构建独立 Release 测试入口，用精确准入的合成插件在真实 Flutter 窗口验证授权、动作、撤销和拒绝，并输出自身渲染截图、结果和退出证据。测试从应用自身捕获画面。`build` 重建产品入口，捆绑同目录 CLI 及 worker，保留 App Sandbox。目录读取与下载导出由系统选择器明确授权，子程序继承沙箱并严格验证签名。Flutter 共享构建目录串行使用，运行 `native` 或 `performance` 后用 `build` 生成产品候选。

客户端版本与构建号来自 `pubspec.yaml`。设置页显示产品版本号。Android 要求安装清单的 `versionCode` 为正整数，Flutter 将构建号 0 映射为 1。`prepare` 从 pubspec 生成界面构建元数据。macOS 打包读取实际 CLI 的 `update build-info`。Android arm64 打包使用固定 Rust 工具链、对应 Android Rust target、NDK 和 libclang，构建 CLI／worker，写入实际二进制摘要并核对 APK 内容。`assets/build-info.json` 是生成资源。客户端 CI 生成应用包和摘要，保存在 Actions Artifacts。[客户端 CI](../../.github/workflows/client.yml)

`performance`构建独立Release测量入口，记录5次进程启动到首帧栅格就绪标记、100次输入到框架提交、侧栏／设置页切换、1万个合成入口及10万行按需列表滚动、FrameTiming和进程RSS；保留全部原始样本、最大值及过程日志。启动样本有限且不清OS缓存，框架提交不等于屏幕显示，合成压力不代表插件业务能力；不套用或关闭非GUI业务延迟门槛。

macOS产品产物：`apps/ekdys-client/build/macos/Build/Products/Release/Ekdys.app`。日志、包体与文件摘要、原生截图在`.cache/client-checks/`。默认产物使用本地 ad-hoc 签名。macOS 的自动登录恢复要求系统接受 Data Protection Keychain 的应用身份，ad-hoc 包无法保存恢复凭据。具备同一 App ID 的 Apple 签名身份和受信 macOS provisioning profile 时，可在 `build` 命令加 `--macos-signing-identity IDENTITY --macos-provisioning-profile PROFILE`，在最终打包签名时嵌入 profile 并写入应用和团队标识。实际登录恢复、正式分发和公证需分别验证。

macOS 通过 Runner 的 `FLTEnableImpeller` 配置选择 Skia Metal，以降低启动内存。升级 Flutter 后使用同一份 Release 界面复测首帧、进程内存和滚动，再决定是否更新渲染器配置。[实测记录](../../docs/development/progress.md)

包体按 `python3 -m scripts.checks.client build` 的 `logical_file_bytes` 核对。Flutter 的 `✓ Built …` 在打包脚本裁剪架构和重新签名之前打印。原生测试入口单独归档并计量，运行 `native` 后按上面的 `build` 命令恢复产品路径的单架构包。

macOS、Linux 和 Android arm64 的客户端桥接从应用位置定位随包 CLI。Linux 的 Flutter 构建会调用 Python 3.11+ 与仓库固定的 Rust 工具链，按 Flutter 目标构建 CLI、worker 及其版本和摘要，支持 Linux x64 与 arm64 构建配置。iOS 原生界面及设备适配已接线，本地第三方插件等待隔离运行宿主。Android 使用包管理器的原生目录。测试插件保存在 `tests/fixtures/plugins/`，测试与产品构建各自取用相应资源。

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
| assets/languages/、lib/languages/catalog.dart | 每语言独立JSON包、统一目录与缺项回退；不允许主题／插件替换宿主语言 |
| lib/theme/ | 主题渲染、名称和样式校验、JSON／ZIP 有界导入、图片存储及默认／当前主题保护 |
| lib/updates/ | 客户端与 CLI 更新协调、发布资产下载及本地暂存 |
| lib/desktop_tray.dart、各桌面runner的desktop_tray | 共享托盘菜单与平台薄适配，不接管业务权威 |
| lib/build_info.dart | 读取构建身份与随包 CLI 版本 |
| lib/bridge/ | 应用级CLI连接、有界帧、呈现解析及失效处理 |
| ../ekdys-cli/src/gui.rs、gui/channel.rs | 精确包准入、Host／WidgetSession组装及专属匿名通道 |
| macos/Runner/MainFlutterWindow.swift | 系统目录与归档选择、限定文件的只读传输及访问回收 |
| test/、test/journeys/ | 界面与真实进程回归，以及独立原生与性能验证入口 |
| android、ios、linux、macos、windows | Flutter平台runner；存在目录不等于该平台已验收 |

macOS arm64 有实际原生控件和账号进程回归。Android arm64 随包提供 CLI 和 worker，参考真机已验证精确准入插件的安装与挂载及回环合成账号会话。其他平台、真实外接键盘和软键盘、隔离、签名及分发的验证范围见[平台矩阵](../../docs/clients/platforms.md)和[实施进度](../../docs/development/progress.md)。

测试资源放在仓库 `tests/fixtures/`，构建与测试输出放在 `.cache/` 和平台构建目录。客户端 `test/` 提供测试入口。主题源文件和可直接导入的示例位于 `themes/`。构建产物、发布流程及签名材料见[客户端构建与发布](../../docs/development/updates.md#flutter-客户端构建与发布)。
