# 目标平台与验收矩阵

五个安装端共用 Flutter 页面和交互，以 macOS 为参考，按窗口和输入设备调整布局。CLI 负责认证、连接、授权和插件执行。系统适配器提供文件、拖放、窗口、播放器、凭据与设备能力。界面只显示当前设备可用的操作。

[客户端说明](../../apps/ekdys-client/README.md) · [原生呈现决策](../decisions/0011-native-client-ui.md) · [服务端部署](#服务端部署矩阵) · [测试范围](#测试层次与证据)

## 客户端目标矩阵

五端均接入了普通账号、管理员、注册和密码找回。[账号契约](../contracts/host/accounts.md) · [连接与登录](../contracts/host/client-ui.md#服务器配置与登录)

| 平台与发行包 | 已验证 | 待实测 |
| --- | --- | --- |
| Windows x64 · 安装 EXE，要求 Windows 10 及以上 | 安装、覆盖、卸载、私密管道、系统凭据和插件包检查 | 最低系统版本、原生表单、签名更新、高 DPI 和多窗口 |
| macOS ARM64 · 临时签名 DMG | 普通登录、邮箱注册、原生资料读写及回环管理操作 | 正式签名与公证、钥匙串登录恢复、Intel 机型 |
| Linux x64 · GTK 预览归档 | 随包 CLI 私密账号传输。ARM64 虚拟机另验插件运行、Secret Service 和通知投递 | 发行版依赖、原生表单、重启恢复、桌面通知和登录启动 |
| Android ARM64 · 发行证书签名 APK | 真机安装插件、持久授权及登录页切换。随包 CLI 通过合成邮箱注册、找回及聊天收发 | 最低系统版本、完整注册与恢复、资料编辑、公告和管理操作。[记录](../development/history/clients.md#共享客户端与聊天的后续批次) |
| iOS ARM64 · 未签名 IPA | 模拟器验证入口、身份回执、取消与无效输入、邮件页切换和密码清除 | [签名与插件分发](ios-distribution.md)、真机账号和管理、文档写回、媒体输出与防窥 |

[主题编辑器](../../apps/ekdys-client/themes/README.md)的组件测试覆盖五种平台设置、中英文和多窗口。文件选择、拖放和辅助功能仍需在各端实测。

[防窥模式](../contracts/host/client-ui.md#应用设置)由窗口报告能力。macOS、Android 和支持桌面合成的 Windows 提供窗口保护，iOS 支持场景遮挡。Linux 的 GTK 窗口未提供可确认的防捕获能力，隐藏开关和状态标识。

### Windows x64 正式版验收

程序安装目录与用户数据分开。偏好、服务器配置、主题及 `plugin-library` 位于 `%APPDATA%\Ekdys`。

- [安装作业](https://github.com/verloren-droom/Ekdys/actions/runs/48243870977/job/148097385683)验证插件库安装、替换和卸载。worker 使用 AppContainer 和 Job Object，安装后的执行与持久授权待验。
- [账号作业](https://github.com/verloren-droom/Ekdys/actions/runs/49112629094/job/151075841406)验证私密管道与 Credential Manager 跨进程读写。托盘通知、剪贴板、Explorer 拖放、多屏及休眠恢复待验。
- [媒体作业](https://github.com/verloren-droom/Ekdys/actions/runs/50239416513/job/154948150773)验证播放、定位、暂停、AAC 解码及关闭时取消读取。音频输出待有播放设备的环境验证。
- 预览包支持下载和保存。正式分发需验证[签名安装包](../development/updates.md#windows-签名归档)的安装、更新和卸载。

### Linux 桌面验收

ARM64 虚拟机通过 D-Bus 通知投递、替换、点击和取消，以及 Secret Service 跨进程读写、清除和锁定检查。Xvfb 下用真实 Flutter 窗口和测试面板验证关闭到托盘、点击通知恢复和面板断开恢复。实际 Wayland 与 X11 桌面上的托盘、拖放、剪贴板和键盘仍需分别实测。媒体播放依赖系统 GStreamer。[桌面适配记录](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L169-L182)

## 客户端开发基线

宿主管理导航、授权、设置、账号和插件生命周期。[插件](../../plugins/README.md)提供业务操作和视图。桌面三端的主窗口与独立工作区共用 Flutter 引擎。收起到[托盘](../contracts/host/client-ui.md#系统托盘)后，用户和服务端均允许后台运行的账号工作区可继续同步。系统通知另行授权。Linux 需要可用的 AppIndicator 库和已连接的桌面面板。

- 认证、连接、授权、撤销和受控数据读写由 CLI 或进程内 Rust 宿主执行。图形界面和系统适配器仅接收获准交付的内容。[客户端契约](../contracts/host/client-ui.md) · [数据保护](../security/data-protection.md)
- [文字剪贴板](../contracts/host/clipboard.md)读写分权，按操作申请。原生接口和完整的插件授权流程分别验收。
- [可选直连](../development/roadmap.md#原生gui之前的可选p2p)由 CLI 管理配对、认证、监听和停止。图形入口和跨设备生命周期待验。

## 服务端部署矩阵

[独立服务端](../../apps/ekdys-server/README.md#快速部署)的启动、私有文件事务和 SQLCipher 存储使用 Unix 适配。Windows 主机通过 WSL 2 部署。文件权限、控制通道、进程和系统密钥由平台层管理，必需的保护不可用时拒绝相关操作。

| 环境 | 验证范围 | 待验事项 |
| --- | --- | --- |
| [Linux](../decisions/0010-m1-reference-environment.md) | ARM64 musl、512 MiB 虚拟机验证 TLS、SQLCipher、worker 强隔离和内存压力恢复。进程退出通知要求 Linux 5.3 及以上 | 独立服务、其他内核与架构、目标 TPM、持续负载和升级恢复 |
| NAS | 低内存目标为 512 MB 至 1 GB | 实体设备的文件系统、隔离、密钥、网络、常驻开销和恢复 |
| macOS | ARM64 本机第一方插件参考环境，覆盖加密存储、故障恢复及[原生检查](../development/progress.md#m2交付单元状态) | 系统供钥、完整隔离和正式部署 |
| [Windows WSL 2](../../apps/ekdys-server/deploy/windows/README.md) | 使用 Linux x64 Reference 归档 | 实机网络、Ubuntu 文件系统和服务管理 |

Windows 原生网络和控制通道已接入适配，完整服务启动、监督和加密存储待接入。Android 和 iOS 仅交叉检查服务端网络库。

## 测试层次与证据

| 层次 | 验证范围 |
| --- | --- |
| 共享逻辑 | 协议、权限、账号隔离、并发、取消、离线去重和恢复 |
| 系统适配 | 线程、资源释放、文件权限、系统凭据、通知及过期回调 |
| 安装与升级 | 指定系统和架构的构建、签名、安装、数据迁移、更新、回滚与卸载 |
| 真实环境 | 输入法、快捷键、焦点、屏幕阅读器、缩放与旋转、前后台、休眠、网络切换、弱网和通知路由 |
| 性能与能耗 | 低配设备冷启动、整进程树内存、延迟、空闲 CPU、唤醒、流量和耗电 |

按[验证规范](../development/verification.md)记录提交、日期、环境、构建方式、场景、结果、日志与未验范围。构建、模拟器和实机结果分别记录。发布前复核拟支持的系统、架构与关键流程，说明沿用既有证据的依据。[构建与签名](../development/updates.md#flutter-客户端构建与发布)

### worker 隔离

- macOS 已验证[继承资源拒绝与回收](../development/history/performance.md#macos继承资源拒绝与内存边界核验)和 [App Sandbox 限制](../development/history/host.md#m3-app-sandbox打包与派生进程限制)。完整权限、资源和延迟目标仍待验。
- Linux ARM64 参考环境已验证[系统调用限制](../development/history/isolation.md#linux计算worker隔离)、[宿主退出](../development/history/isolation.md#linux宿主退出与worker终止)、[继承描述符](../development/history/isolation.md#linux继承描述符准入与资源释放)和[标准端点](../development/history/isolation.md#linux标准端点准入)。准入要求真实 procfs。[压力测量及尾延迟](../development/history/performance.md#linux参考组合与回复背压修复)

## 插件设备操作

| 客户端 | 系统适配 |
| --- | --- |
| Android | 系统 BLE 扫描（Android 12 及以上）、NFC Reader Mode、Vibrator、网络粗略定位、Camera2、AudioRecord、前台文字剪贴板及系统通知。硬件特性均为可选，相机和麦克风分权。位置使用前台粗略许可，蓝牙使用扫描许可。 |
| macOS | CoreBluetooth、CoreLocation、AppKit 触感与文字剪贴板、AVFoundation 单帧拍照与短时录音、系统通知。触感由系统设备决定，NFC 返回不可用。 |
| Linux 桌面 | 支持 GTK 前台文字剪贴板读写和可用时的 Freedesktop 插件通知。设备采集返回不可用。Linux 构建会在 Flutter 同目录安装 CLI 和 worker。GNU ARM64 双程序已在 512 MiB Linux VM 用四个合成插件验证。X11／Wayland 图形剪贴板、通知呈现及交互另验。 |
| iOS | CoreLocation 前台粗略位置、UIKit 本机文本与附件剪贴板、CoreBluetooth、Core NFC、触感、AVFoundation 相机与短时音频、系统通知适配。模拟器通过合成定位、取消／拒绝、私有剪贴板和格式测试；相机、麦克风、BLE、NFC 及触感在模拟器报告不可用。真机待验。产品缺少可安全运行本地第三方插件的 CLI 宿主，当前只提供受限界面。 |
| Windows | 前台纯文本剪贴板读写和系统托盘通知。自动通知要求托盘已就绪且系统可接收通知。设备采集返回不可用，图形交互待实机验证。 |

五端账号提醒支持服务器公告、注册审批和头像审核，iOS 与 Windows 的系统呈现和点击恢复待实机验证。Windows 与 Linux 的桌面账号桥接共用登录会话绑定、插件工作区与设备在线目录。插件操作通过随包 CLI 复核安装摘要与账号授权。自动通知只显示宿主的通用提示。

文本导入共用 Flutter 选择与校验逻辑。Android 通过系统文档选择器读取用户指定的单个文件，其他平台复用已注册的文件选择器。文档审阅支持逐段应用和撤销。macOS 和 iOS 通过文件协调写回原文档。Windows 和 Linux 共享文件身份及修订校验。只读文件、多硬链接和无法保留访问权限的文件使用副本。Android 通过系统文档提供方保存副本。入口仍需可运行插件的本地宿主。

平台适配器只检查能力可用性、处理系统许可及执行指定的单次操作。GUI 加载和安装插件都不会主动扫描、定位、拍照或录音。插件侧接口和数据预算见[前台设备按钮](../contracts/host/widgets.md#前台设备按钮)。
