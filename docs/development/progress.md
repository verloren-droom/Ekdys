# 实施进度与证据台账

更新于 2026-12-20。当前推进 M3／M4、Flutter 共享客户端和第一方插件参考流程。正式非 GUI 产品、完整客户端、跨设备 P2P 及所选 Linux 基线的严格性能资格以[剩余交付出口](#剩余交付出口)为准。原性能诊断和安全检查分别保留在[性能记录](history/server.md#worker入口前长尾与重定位格式对照)和[安全记录](security-review-20261119.md)。

此前逐批日期、计数、失败及当时待办完整保留在[历史实施与验证记录](history/README.md)。后续通过不改写旧证据，也不代表原故障根因已修复。

## 当前结论与下一步

客户端、SDK 和第一方插件统一使用分组语言目录。提交 `4558778` 的两端产品检查因测试插件摘要和工作区步骤断言过期失败，复核构建内容并更新夹具后，`612e6d8` 的三项产品检查和五端构建通过。原生 SQLCipher 八阶段验收用时 130.052 秒，预算 270 秒。 [原失败](https://github.com/verloren-droom/Ekdys/actions/runs/50475350336) · [产品复验](https://github.com/verloren-droom/Ekdys/actions/runs/50477124797) · [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/50477124847)

插件目录不再逐项拉取图标。macOS ARM64 的 333 项 Flutter 测试在 300 秒原限时内通过，耗时 292.87 秒，检查进程未遗留后代。采用真实 CLI 和合成回执验证按需订阅、前台请求优先、卸载、管理会话失效及托盘挂起恢复。macOS 和 Linux 的同一插件归档原先只有 gzip 系统标记不同，SDK 现在对两条压缩路径统一该标记，并对最终字节计算摘要。 [图标契约](../contracts/host/package-sources.md#插件图标)

macOS ARM64 同机私网 TLS 测试保持两条已认证会话，8、16、32 并发的 192、384、768 个短连接就绪检查全部完成，分别约 1225、1220、1306 次／秒。业务消息交付另按每轮 600 条消息和 1200 次 Ping 交替对照，原实现和新实现均出现单次延迟超过 25 毫秒，严格性能资格仍待验。 [性能基线](verification.md#性能基线)

服务端归档内置 `ekdys-server setup`，账号和邮件操作复用原私密终端，客户端连接配置由 CLI 持有。macOS ARM64 在独立测试归档中将可执行搜索路径限制为解压目录，完成管理员创建、密文检查和重新认证。另验配置邮件、取消、重复日志和无终端拒绝，使用合成数据。测试环境声明归入开发工具。 [配置向导](private-setup.md)

提交 `52678e8` 的五端客户端和三项产品检查通过。Linux 作业曾在 Dart 分析成功后发现分析服务晚于父进程退出。现由专用进程等待并回收该命令的后代，保留原进程组和超时检查。Windows 与 Linux 作业验证独立工作区、提前关闭播放器、重新打开和视频定位、播放、暂停与释放。Windows 另验 AAC 转 PCM，缺少音频输出设备时仍需实机复验声音。 [原失败](https://github.com/verloren-droom/Ekdys/actions/runs/50231348689/job/154921881942) · [客户端复验](https://github.com/verloren-droom/Ekdys/actions/runs/50239416513) · [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/50239416537)

SDK 自身打包、插件编译、资源合并和归档统一由 Node.js 执行。项目 `package.json` 维护双端共享信息，目标清单维护清单格式、宿主接口版本、权限、贡献和插件依赖。macOS ARM64 在仅提供 Node.js 工具的离线环境从源码打包 SDK，安装后完成双端 TS／JS 插件构建及二次归档，逐字节核对结果和 SHA-256。第一方 AI Agent、聊天双端的三个归档均通过 CLI 安装与复核。[SDK 构建](../../sdk/ts/GUIDE.md#在仓库中构建与测试) · [插件构建与归档](../../sdk/ts/README.md#构建并导出插件)

Windows 和 Linux 的共享账号工作线程接入管理员登录、恢复、管理与退出。macOS ARM64 上使用 GLib 传输、随包 CLI 和合成 TLS 服务，验证管理员恢复、拒绝错误配置摘要、停服确认及注销撤销。完整测试目录补齐 worker 后，14 项公开配置及会话集成回归和两项传输测试通过。原生窗口、系统保管及真实服务器管理联验待补。[账号入口](../contracts/host/client-ui.md#服务器配置与登录)

iOS 接入管理员登录、恢复、服务器管理、设备目录和退出。Apple 两端共用管理入口、身份回执和动作校验。macOS ARM64 上的 Flutter 账号回归 37 项通过。iOS 27 ARM64 模拟器上的四项原生测试覆盖入口匹配、登录回执、管理失败回收和取消后新建通道。签名真机完整管理旅程和本地插件运行仍待验。[客户端矩阵](../clients/platforms.md#客户端目标矩阵)

`v0.1.1` 客户端、CLI、SDK、服务端和两个插件的发布附件已按 `f1dd3a0` 覆盖。四份公开清单及附件摘要已核对。原 Git 标签仍对应初始源码，发布说明另列实际构建提交。SDK 从发行页下载后在仓库外验证了初始化、默认预览、按文件变化切换开发入口及正式导出。 [五端构建](https://github.com/verloren-droom/Ekdys/actions/runs/49504789699) · [客户端发行](https://github.com/verloren-droom/Ekdys/releases/tag/v0.1.1)

提交 `7dddf5e` 的 Windows 安装测试在恢复账号时返回 `server_channel_failed`，Ubuntu 产品检查在八配置替换夹具复用旧期限时失败。Windows 启动器现从系统目录构造受限环境，传输夹具验证套接字创建。注册表读写使用原地加解密，替换测试使用最后一次提交的已验证回执。原期限下 Ubuntu 和原生存储作业已通过。Windows 与 Linux 的会话现按配置与账号切回，交接前取消会丢弃候选。macOS ARM64 的 GLib 与真实 CLI 联调 12 项通过，含双配置切换、移除历史及取消时的存储检查。 [首次安装失败](https://github.com/verloren-droom/Ekdys/actions/runs/49214561486/job/151401851761) · [首次产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/49214561404) · [产品复验](https://github.com/verloren-droom/Ekdys/actions/runs/49217574159)

提交 `814d7c9` 的五端构建和三项产品检查通过。Windows 和 Linux 现已接入普通账号表单和共享会话。macOS ARM64 使用 GLib 传输、桌面静态库、合成凭据存储及真实 CLI 跑通固定证书 TLS 回归，覆盖恢复、切换失败保留原会话、资料、头像、设备、公告、改密拒绝和退出。两端实际窗口、系统存储与重启联动待实机验证，邮箱注册／找回、管理员与账号插件工作区待接入。 [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/49210259355) · [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/49210259218) · [账号契约](../contracts/host/client-ui.md#服务器配置与登录)

提交 `bb83e84` 的五端客户端构建全部通过。Windows x64 安装作业通过随包 CLI 私有管道准入、Credential Manager 跨进程读写及首次安装、覆盖安装和卸载。Linux x64 客户端作业通过私密传输及 Secret Service 回归。Ubuntu 与 macOS 产品作业通过。独立 SQLCipher 作业首轮在服务端并发夹具初始化时收到 worker 的 `deadline_exceeded`，同一提交按原期限重跑通过。本机服务端库阶段按原并行度复验 620 项通过、28 项专项跳过。 [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/49112629094) · [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/49112628982) · [SQLCipher 复验](https://github.com/verloren-droom/Ekdys/actions/runs/49112628982/job/151084813404)

普通账号前端复用同一 Rust 会话完成连接检查、设备请求及退出。会话持有私密帧密钥和命令序号，拒绝旧回执和失败后的重发。macOS ARM64 的公开配置与 TLS 回归 10 项通过，覆盖记住会话、恢复、在线设备和收到回执后自然退出。桌面原生窗体及平台桥接待接入。 [客户端契约](../contracts/host/client-ui.md#服务器配置与登录)

提交 `7f061f8` 的 Android、iOS、Linux 和 macOS 客户端构建及三项产品检查通过。Windows 的独立传输夹具通过，安装后的随包 CLI 在读取首帧前退出。Windows 管道已改为设置当前用户为所有者并给继承端保留读取 ACL 所需的 `READ_CONTROL`，Windows x64 GNU 已交叉构建并链接，安装复验待运行。 [客户端作业](https://github.com/verloren-droom/Ekdys/actions/runs/49108399865) · [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/49108399904)

Windows 和 Linux 新增登录恢复记录的系统存储适配。隔离的 Linux ARM64 虚拟机用 Ubuntu 24.04 的 GNOME Keyring 和临时 D-Bus，跨进程验证写入、读取、替换、配置摘要不符、清除、服务缺失及默认集合锁定。服务读回的媒体类型可被规范化，记录仍按固定格式和配置摘要验证。Windows x64 GNU 的生产和凭据夹具代码通过编译链接，Credential Manager 待 Windows 原生作业验证。两端仍需接入图形登录和应用重启恢复。 [客户端契约](../contracts/host/client-ui.md#服务器配置与登录) · [平台矩阵](../clients/platforms.md#客户端目标矩阵)

Windows 和 Linux 的原生账号传输接入构建。Windows 沿现有私有异步管道和作业管理启动 CLI，Linux 用 GLib 子进程及匿名套接字对。两个平台增加同一组传输、取消、超时、回收及随包 CLI 准入测试。macOS ARM64 已运行 GLib 适配的两项夹具，Windows x64 GNU 交叉构建和链接通过，原生运行通过各自的客户端作业取证。桌面图形账号、凭据保管和会话恢复仍待接到该传输。此前 `4e922e2` 的五端构建和产品检查已全部通过。 [客户端契约](../contracts/host/client-ui.md#服务器配置与登录) · [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/49106338460) · [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/49106338450)

普通账号、管理员、邮件和账号插件工作区分别声明能力。macOS 与 Android 保持已接入的入口，iOS 单独声明普通账号和邮件。退出回执交付后，三个原生适配器保持私密通道有效直至执行入口结束。Rust 前端复用 CLI 的配置绑定、有界加密帧和登录请求，校验回执所属服务部署和账号。macOS ARM64 通过 121 项相关 Flutter 回归及后续 20 项账号复验，CLI 单元及公开配置回归 85 项通过、1 项剪贴板专项跳过。macOS 原生账号通道已通过合成登录、资料与公告、退出及子进程回收实测。Windows x64 GNU 通过 CLI 账号夹具交叉检查。Windows／Linux 仍需原生窗体、系统凭据及恢复接入。 [账号契约](../contracts/host/client-ui.md#服务器配置与登录) · [平台矩阵](../clients/platforms.md#客户端目标矩阵)

iOS 的原生账号界面接入邮箱注册、审批状态和找回。服务端配置和本地化文案来自当前选择。Apple 共用 Keychain 登记证明、验证码等待及回执校验，Rust 核对密码找回回执是否对应选定密码。提交 `427db94` 的五端构建、Ubuntu 与 macOS 产品检查和原生 SQLCipher 均通过。Flutter 账号 19 项、Rust 账号 11 项、服务端自定义密码找回及 iOS 模拟器表单切换和清理通过。iOS 完整安装应用的局域网旅程、管理员及第三方插件运行，Windows／Linux 图形账号和凭据保管仍待验收或接入。 [客户端矩阵](../clients/platforms.md#客户端目标矩阵) · [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/49092435163) · [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/49092435204)

`v0.1.1` 五端公开安装附件按 `931545b` 的构建替换，`latest.json` 同步更新。Android APK 使用经核对的原发行签名身份。Windows 和 Linux 沿既有预览包格式，iOS 仍为未签名归档。替换后重新核对公开附件的名称、大小和 SHA-256，并确认原版本标签提交。 [公开发布](https://github.com/verloren-droom/Ekdys/releases/tag/v0.1.1) · [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/49081367988) · [Android 签名](https://github.com/verloren-droom/Ekdys/actions/runs/49085260594)

公开配置的登录、注册与管理共用一套本机加密帧和 Unix／Windows 通道适配。账号工作区通过借用的保管接口读取并更新持久批准，缺少保管时提供会话内批准。macOS ARM64 的 33 项定向回归及 CLI 严格 Clippy 通过，含真实 CLI TLS 登录到退出、注册、管理和持久批准。2 项大文件专项按条件跳过。Windows x64 GNU 链接了同一回归，Android ARM64 与 iOS ARM64 模拟器目标通过 CLI 交叉检查。Windows 原生账号窗体、系统凭据存储及 iOS 安装运行时仍待接入。 [跨端边界](../architecture/overview.md#跨端一致性与维护成本)

公开配置的管理员命令 `manage-public` 和邮箱注册命令共用受保护的本机通道。管理员选择、TLS 认证和发布确认由同一 CLI 实现处理。macOS ARM64 的公开配置、注册和管理回环回归通过，Windows x64 GNU 交叉检查通过，随包 MSVC CLI 的实际结果待复验。Windows 注册夹具显式读回对端 TLS 关闭通知后再释放连接。图形账号入口和持续登录适配仍待完成。 [客户端契约](../contracts/host/client-ui.md#服务器配置与登录)

GitHub 插件安装以精确 Release 标签链接为入口。CLI 校验附件及构建归档，检查更新时按相同发布标识和三段数字版本选择候选。第一方发布流程仅上传 Release 附件。已实测公开的 `plugin-chat-ts-v0.1.1` 客户端归档安装、包摘要复核及当前版本检查。macOS ARM64 的 CLI、核心、包准入及原生更新共 147 项 Rust 测试通过，1 项显式跳过。Flutter 92 项、SDK 91 项及发布工具 3 项通过，Windows x64 GNU 交叉检查通过。Flutter 测试首轮遇到磁盘不足，后续修正签名计划与在线候选使用独立版本的测试断言，三套组件测试复跑通过。 [插件包来源](../contracts/host/package-sources.md) · [真实下载标签](https://github.com/verloren-droom/Ekdys/releases/tag/plugin-chat-ts-v0.1.1)

SDK 将 `ekdys-plugin init` 和 `ekdys-plugin build` 打包为一个 `.mjs` 文件。安装 SDK 即取得构建依赖。初始化支持客户端、服务端及空白 TypeScript 或 JavaScript 入口，本地构建无需 GitHub 仓库。SDK 打包检查在仓库外安装，核对空白模板、双目标、本地包与 Release 附件、资源与语言、重复构建及失败后保留现有产物。第一方插件共用同一输出逻辑。 [构建与导出](../../sdk/ts/README.md#构建并导出插件)

初版替换仍使用 `0.1.1`。聊天和 AI Agent 清单保留原版本，来源只声明 Release 标识。Rust／TypeScript 清单、CLI 来源收据与客户端测试同步迁移。本机 140 项 Rust 回归、13 项 Flutter 回归和 91 项 SDK 测试通过，另有 1 项 Rust 夹具显式跳过。本次采用同标签替换附件，常规更新继续选择严格更新的版本。 [来源契约](../contracts/host/package-sources.md)

管理员可设置普通账号新注册的邮箱域名允许列表，空列表允许全部域名。审批、发码与激活复用服务端加密策略快照，激活在提交期间持有策略读租约。已注册用户的登录、找回、修改密码及换邮箱沿原流程。macOS ARM64 的 17 项注册及邮箱回环回归、6 项 Flutter 管理界面回归、严格 Clippy 和文档检查通过。 [普通账号契约](../contracts/host/accounts.md#注册审批)

Windows MSVC 已通过异步读取消和回收、原生控制帧及退出唤醒。离线签名夹具提前关闭写端，子进程因此拒绝已断开的管道。夹具现在由启动者保持写端并在排空后交付 EOF，同时监督并回收直接子进程。修正后的测试已通过 Windows x64 GNU 链接，并移到打包前的 Windows 原生检查。 [首次原生作业](https://github.com/verloren-droom/Ekdys/actions/runs/48719724667/job/149762891449)

客户端 `register-public` 移出 Unix 限制。Windows 只接收直接启动者创建的私有异步管道。各平台共用有界加密帧、原期限及固定 TLS 注册入口，输出帧头由一次写入交付。macOS ARM64 的真实 CLI 通过注册状态与公开配置 5 项、远程账户 23 项，2 项显式跳过。Windows x64 GNU 通过 CLI 与注册状态夹具交叉检查，安装作业使用随包 CLI 运行同一合成 TLS 旅程。Windows 的图形账号、凭据恢复及持续登录另待接入。 [客户端接入](local-servers.md)

Windows 服务端可执行程序接入离线 `--sign-bootstrap` 和 `--sign-control`。签名和控制 framing 复用共享实现。Windows 适配校验直接启动者和私有异步字节管道，在后台退出时取消并收回同一次读取。Unix 的审批、存储交接和监督只引用控制适配，不直接维护描述符。macOS ARM64 的 SQLCipher 服务端二进制 34 项通过。签名和授权启动专项 11 项通过，1 项显式跳过。串行启动套件两次均为 84 项通过、42 项显式跳过，各有一个不同夹具在 1 秒内未返回 worker 首字节。诊断显示原请求已完整写入，两个夹具单独复验均通过。第三次按原期限和真实 worker 串行复验通过 85 项，42 项显式跳过。Windows x64 GNU 已链接服务端、管道和签名测试。真实句柄取消、共享控制读帧和签名进程已接入 MSVC 原生作业。Windows 的实际 `--serve` 仍需接入启动与监督、私有文件事务和加密存储。 [控制契约](../contracts/host/events.md#管理与后台收尾) · [签名契约](../contracts/host/event-sessions.md)

Android 开发构建再次在 Flutter 的 Kotlin JVM 插件解析阶段失败。已核对 Maven Central 与其 Google 托管镜像提供相同的插件标记和实现 POM 字节。Android CI 的 Kotlin 插件仓库先查询镜像，继续提供原 Maven Central 和 Gradle Plugin Portal。原有一次有界重试在失败时保留详细仓库解析日志。 [Android 失败作业](https://github.com/verloren-droom/Ekdys/actions/runs/48710811512/job/149733341421)

Windows 原生验收通过首次安装、窗口复用、随包 CLI 和隔离 worker。覆盖安装由 Restart Manager 结束旧应用和 CLI 后已写完文件，随后在安装后步骤超时。worker 配置改为由安装器以无控制台方式启动并接收固定诊断。安装验收检查首次与覆盖安装的 worker 配置回执。 [Windows 原生作业](https://github.com/verloren-droom/Ekdys/actions/runs/48707296587/job/149721591487)

受信记录清理在一次 Store 写事务内复用两条 SQL 语句，逐次执行后清除替换正文的绑定。事务仍逐条复核修订和取消状态，提交前复核原 Host 授权。本机 macOS ARM64 通过 SQLCipher 库回归 67 项和读写、复制、交接集成回归 17 项，3 项显式专项跳过。存储 Clippy 和 246 项工具测试通过。本机完整工作区复跑在 Rust 测试链接阶段因磁盘空间不足结束。 [受信记录清理](../contracts/host/storage.md#受信记录清理)

提交 `6e155e2` 的 GitHub macOS、Ubuntu 产品检查及原生 SQLCipher 全部通过。原生作业用时 250.417 秒，完成八阶段、四次 Store 强制终止恢复、十一项产物校验及文件故障检查。客户端的 macOS、iOS、Linux 构建通过，Android 开发包在 Gradle 依赖解析失败后同提交复跑通过。Windows 原生服务端控制帧、对端 TLS 和 Flutter 桥接回归通过，安装验收随后超时。现将 Windows 安装旅程移入独立脚本，分别记录首次安装、覆盖安装及卸载，单次安装器进程等待上限 90 秒。原生 Rust 检查复用打包的构建目录。 [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/48699131758) · [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/48699131710)

GitHub 的 macOS 和 Ubuntu 工作区检查发现两处 Rust 格式差异，已按固定工具链修正。三次 macOS 原生存储作业均通过前八阶段及四次 Store 强制终止恢复，随后文件增长故障夹具在准备阶段失败。复制夹具已按逐条分配的初始修订验证写入、失败目标和新所有者恢复。本机沿原 64 KiB 文件增长限额通过写入和复制的六个子进程，原 270 秒验收计划及十一项产物校验继续适用。 [工作区失败日志](https://github.com/verloren-droom/Ekdys/actions/runs/48696841755/job/149686099948) · [原生存储失败日志](https://github.com/verloren-droom/Ekdys/actions/runs/48696841755/job/149686099962)

服务端控制输入的命令行和固定长度秘密帧使用同一份平台无关解析。Unix 适配负责等待输入、后台退出通知和原秘密通道校验。macOS ARM64 SQLCipher 的服务端二进制 34 项和真实启动 85 项通过，42 项显式专项在本次启动套件中跳过。Linux ARM64 musl 的 8 项控制输入回归在 512 MiB 参考虚拟机通过。Windows x64 GNU 构建并链接同一解析的测试二进制，已加入 Windows 原生作业。Windows 尚需实际控制输入和监督适配。 [控制契约](../contracts/host/events.md#管理与后台收尾)

聊天历史从服务端账号目录读取经过确认的注销状态。普通联系人引用仍只返回有效账号资料。CLI 将已注销 ID 交给共享渲染器移除已缓存头像，聊天控件保留原作者 ID 和消息序号，并为作者和引用提供中英文标签。macOS ARM64 的账号持久化回归、CLI 定向检查、聊天包构建与两项 Flutter 会话回归通过。Windows x64 GNU 默认服务端与 CLI 通过交叉检查。生产自助注销与恢复入口仍待接线。 [账号投影](../contracts/host/accounts.md)

Store 已接入受信记录清理事务。候选持有原 Host 读写票据，只允许修改当前记录，关联记录从同一快照读取。预检拒绝或提交条件失效时保留全部原记录。公开记录的初始修订从全局提交修订分配，删除后重建会拒绝旧 CAS 和旧分段下载。macOS ARM64 SQLCipher 存储 84 项与服务端定向 55 项通过，四次 Store SIGKILL 恢复验证通过。完整八阶段复验两次止于第六阶段的同一用例，出站积压测试的初始化 worker 在 1 秒内未返回首字节。原产物单独复验该用例通过，按原顺序带五项相邻网络用例复验也通过。完整验收仍待定位。生产账号注销入口和 Windows 原生 SQLCipher 另待接入。 [存储契约](../contracts/host/storage.md#受信记录清理)

Windows 的认证 WebSocket 连接使用 Mio 同时监听 TCP 及原出站队列的可读信号。共享 TLS／WebSocket 层持有期限和收发状态，Windows 适配负责非阻塞套接字与就绪信号。macOS ARM64 的监听、队列唤醒、取消期限和 TLS 登录共 9 项回归通过，服务端严格 Clippy 通过，Windows x64 GNU 服务端测试二进制链接通过。Windows 原生回归已加入客户端构建作业，原生执行和资源实测待验。Windows 服务端启动、账号文件、控制和 SQLCipher 仍有适配缺口。 [会话契约](../contracts/host/event-sessions.md) · [平台矩阵](../clients/platforms.md)

账号会话接收插件调用、租约、公告、资料和头像请求正文时释放共享账号目录锁。头像只在重新核对会话后写入。聊天关键词过滤对已规范化文本跳过逐字符前缀规范化，以有界整数数组记录命中范围，保留 Unicode 组合、展开、格式控制和相交词的遮盖规则。macOS ARM64、Node 24.22.2 上使用同一打包插件入口、四个并行 VM、每轮 1,600 次合成发送，交替测量三轮。每秒调用数由 1,618／1,912／1,909 升至 9,663／9,525／9,128，p99 由 10.00／6.05／5.82 ms 降至 2.40／2.86／3.48 ms。负载仅覆盖插件处理。 [账号会话](../contracts/host/accounts.md) · [聊天规则](../../plugins/chat-ts/docs/protocol.md)

本次 macOS ARM64 Release 的 600 轮私网 TLS 双会话测量完成 1,200 次 Ping 及 600 次交付。两发送方交付 p99 为 44.738／59.752 ms，最大值 189.068／136.969 ms，13 次交付超过 25 ms，进程树采样峰值 RSS 为 6,224 KiB。最慢样本在计划到达后 1.742 ms 完成发送，188.641 ms 收到回执。对应请求从宿主开始执行计时，10.490 ms 写完 worker 输入，183.617 ms 读到首个响应字节。原始报告为 `.cache/performance/server-lan-account-locks-20261210.json`。工作区验收曾在 180 秒时限内未跑完，另一次监督夹具准备 6,357,056 字节请求用时 921 ms，在创建子进程前已超过 750 ms。同条件再验完整工作区通过，两次失败保留供后续定位。 [性能验收](verification.md#局域网会话测量)

事件路由规则归平台无关核心。依赖树确认默认和 SQLCipher 配置的 Engine 均可独立于直连库和 rustls 构建。直连层在事件提交和响应交付时复核外层授权、取消及连接期限，监督器定时唤醒保留待认证连接。本机 27 项直连单元测试和 9 项真实监听回归通过。Windows x64 GNU、Android ARM64 和 iOS ARM64 模拟器通过直连库、Engine 和服务端库交叉检查，Linux ARM64 和 x64 GNU 通过核心库交叉检查。 [事件路由](../contracts/host/peer-connections.md#共同事件操作)

聊天插件包已验证账号注销的逐记录规则。群主身份阻止注销，群成员移除后保留其他成员的发言和原消息序号，清除本人正文、回复引用片段和附件元数据。附件分片按发送者及同一快照中的批次复核，缺失父记录、归属冲突和未来代次均拒绝。私聊保留另一方已获准读取的历史，并关闭发信。当前规则覆盖插件包执行，服务端存储仍待接通全范围事务、重启恢复和客户端确认。 [聊天契约](../../plugins/chat-ts/docs/protocol.md#账号注销时的聊天数据)

普通账号目录现在能持久保存注销状态。在密码复核、确认 ID 匹配和数据所有者预检后，目录在资料锁内撤销登录、设备及本人授权。删除只作用于该 ID 认证过的昵称和头像，管理员查询保留 ID 与状态。macOS ARM64 默认与 media／SQLCipher 配置的双用户回归均通过，涵盖预检失败、换号、旧会话撤销、待清理重开和保留另一用户的资料。默认配置另验证同一邮箱重新注册获得新 ID，旧 ID 及旧密码失效。恢复注销前完整目录及登录预算密文后，独立状态所有者拒绝重新激活，旧账号仍无法登录。Flutter 账号确认和管理详情回归共 3 项通过。生产自助入口仍待服务端接入跨数据所有者清理、群主预检与恢复验证。 [账号注销](../product/accounts.md#普通账号主动注销)

无参数工作区验收通过，包括 Rust、严格 Clippy、SDK、插件构建、246 项工具测试、CLI 夹具和文档。此前一次启动夹具在正常 worker 进入前达到原一秒期限，四线程复验触及工作区 180 秒期限；八线程复验另发现非阻塞监听夹具尚未就绪。修正监听夹具后按默认并发和原期限通过。worker 偶发启动超时继续保留原记录。本轮未复测 25 ms 局域网性能预算。

TypeScript SDK 的 `createDataRequest` 统一接受具名的 `InputSelection`。聊天集成调用和开发指南已迁移。SDK 与夹具的 91 项测试通过，包含输入快照、额外字段及 getter 拒绝。 [SDK 开发指南](../../sdk/ts/GUIDE.md#受控记录与完整下载)

SQLCipher 的文件身份、私有打开、目录锁和同步移到 Unix 文件适配。存储层负责数据库主文件与附属文件的生命周期、备份摘要和错误终态。macOS ARM64 的 SQLCipher 测试通过 82 项，覆盖活跃文件位置变更、权限、WAL、备份和重新打开，另有 4 项显式检查夹具未运行。Windows SQLCipher 仍需同等的文件身份、附属文件保护、锁和持久化验证。 [Unix 文件适配](../../crates/ekdys-storage/src/location/unix.rs) · [存储契约](../contracts/host/storage.md)

macOS ARM64 优化构建在默认私网 TLS 上完成 600 轮双会话测试，共 1,200 次 Ping 和 600 次消息交付。两发送方交付 p99 分别为 19.366 和 26.214 ms，最大值分别为 73.103 和 35.440 ms。5 次交付超过 25 ms。最慢样本发起前迟到 33.287 ms，写完到回执用时 39.141 ms，进程树采样峰值 RSS 为 7,216 KiB。原始报告为 `.cache/performance/server-lan-portable-startup-ee5f9d1.json`。 [性能验收](verification.md#局域网会话测量)

服务端将受信启动配置解析从 Unix 可执行程序移到共享库。正式启动直接使用配置选定的路径、引导信任、监听地址及准入规则。macOS ARM64 的配置单元测试和四项默认私网 IPv4 生命周期回归通过，覆盖 TLS 校验、控制终端和监听故障后收尾。Windows x64 GNU 交叉检查通过，配置单元测试已接入 Windows 原生作业。Windows 可执行服务仍需控制、监督及 SQLCipher 文件适配。 [启动配置](local-servers.md#标准服务端启动配置) · [服务端平台范围](../clients/platforms.md#服务端部署矩阵)

客户端启动契约统一了原生选定 CLI 的路径核对与握手前的固定错误回执。本机 14 项 Flutter 桥接回归通过，覆盖拒绝错误路径、无效插件库和修正后恢复。Rust CLI 的 Clippy、Windows x64 GNU 目标检查和文档检查通过。前一提交的 Android、iOS、macOS 与 Linux 客户端作业通过，产品检查通过。Windows 原生 WER、隔离、构建和插件存储回归通过，安装后的 CLI 以状态 1 退出。Windows 运行器在退出时从专属诊断管道读取有限字节，仅转交识别出的固定启动错误。该诊断待 Windows 安装作业复验。 [客户端作业](https://github.com/verloren-droom/Ekdys/actions/runs/48508119330) · [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/48508119439)

2026-12-10，共享直连库的单次交换、密码端点、有界 TLS 接入、事件响应和文件流均已接入 Windows 就绪适配。接入池在 Unix 使用栈上描述符数组，在 Windows 复用监听器的 Mio 队列。认证后的连接退出接入队列，由单会话接管。Rust 1.99.1 的 macOS ARM64 通过 27 项库测试及 6 项真实 TLS 夹具，覆盖取消、满池和许可回收、连续事件、密码端点及两种文件传输。Windows x64 GNU、Linux ARM64 musl、Android ARM64 及 iOS ARM64 模拟器的共享库与调用方通过交叉检查。Windows 与 Linux 的原生回归已加入构建作业，实跑及同负载资源比较待验。 [直连契约](../contracts/host/peer-connections.md) · [平台矩阵](../clients/platforms.md)

本机工作区验收通过，包括实际 QuickJS worker 超时退出和新调用恢复，日志为 `.cache/platform-peer-workspace-serial-20261210.log`。同次优化开发构建经默认私网 TLS 完成 600 轮、1,200 次 Ping 和 600 次消息交付。Ping p99 为 19.292 ms，两发送方交付 p99 分别为 22.696 ms 和 27.034 ms，最大值分别为 157.301 ms 和 118.782 ms。8 个样本超过 25 ms，未达标。最高样本从写完到收到回执用时 145.733 ms，进程树采样峰值 RSS 为 7,360 KiB。原始结果为 `.cache/performance/server-lan-peer-followup-600-20261210.json`。 [性能验收](verification.md#局域网会话测量)

局域网基准在完整负载结束后读取原有管理指标及最慢的三个 worker 执行报告。分段基线记录 600 次派发累计 6.070 秒，601 次应用执行（含一次初始化）累计 5.979 秒。Actor 排队、广播和网络写入的最大值分别为 2.882、0.478 和 0.819 ms。最慢 worker 调用为 65.088 ms，父端观察到 spawn 返回与首响应之间相隔 64.259 ms。子端独立记录从入口至求值结束为 1.689 ms。两套检查点需要同一时钟锚点才能继续区分子进程入口前与宿主未被调度的时段。 [基准入口](../../scripts/benchmarks/server_lan.py) · [时钟对照记录](history/server.md#worker入口前长尾与重定位格式对照)

同一 worker 镜像的两次对照运行均完成 600 轮及全部请求，分别有 9 和 17 次交付超过 25 ms。跳过空就绪周期的重复探测在逆序复测出现一次回执读取超时。将 stderr 的设备打开交给子进程启动动作后，全部请求成功，交付最大值为 124.228 ms，15 次超过 25 ms，进程树 CPU 时间为 4.342 秒，两次对照分别为 4.210 和 4.148 秒。后一候选的执行器原生测试、Clippy、Linux musl 交叉检查和真实 worker 协议测试通过。两项候选均已撤回，独立报告保留在 `.cache/worker-readiness-paired-20261210/`。 [性能验收](verification.md#局域网会话测量)

2026-12-10，服务端网络库的监听适配统一拥有创建、接收和就绪等待。Unix 描述符创建保护集中于适配层，Windows 持有 Mio 1.2.5 就绪队列和监听套接字，连接就绪后立即接收，停止检查沿原 25 ms 周期。Mio 版本和功能由工作区依赖统一维护。macOS ARM64 的 70 项网络回归通过，包含连续接入、停止后拒绝 bind／accept 及恢复。Rust 1.99.1 的 Windows x64 GNU 库与测试、Linux ARM64 musl 库、Android ARM64 NDK 26.3 库、iOS ARM64 模拟器库交叉检查通过。Windows 原生监听回归已加入客户端作业，尚未运行。Windows 服务端启动监督和加密持久化仍待接入，本次没有测量 Windows 性能。 [监听器](../../apps/ekdys-server/src/net/listener.rs) · [平台矩阵](../clients/platforms.md#服务端部署矩阵)

同一工作区的完整默认验收通过，包含 Rust 工作区测试、SDK 90 项测试、工具脚本 246 项测试、CLI 夹具、Clippy 和文档。局域网迁移遗漏的授权审计夹具已补齐实际地址和证书 SAN。日志保存在 `.cache/platform-listener-workspace-20261210.log`。SQLCipher 专项、严格负载及原生图形预检继续按下文各自结果判断。

2026-12-10，Unix TLS 事件服务的监听、消息边界、响应编码与交付复核由 `ekdys-peer` 持有。共享 Engine 执行原请求号、权限、修订和提交检查。本机两项事件回归通过，覆盖真实回环 TLS、共用请求号及失效前后恢复。Android 与 macOS 客户端按原生启动器报告的能力选择受控启动和交接，缺少私有插件库时拒绝启动。Flutter 桥接回归 11 项通过，包含真实 CLI 与 worker。 [对端事件契约](../contracts/host/peer-connections.md#共同事件操作) · [客户端桥接契约](../contracts/host/client-ui.md#交互与失效)

Rust 1.99.1 在 macOS ARM64 工作区完成 Android ARM64 默认配置的 CLI、worker 和服务端链接，使用 NDK 26.3、API 24。Linux ARM64 musl 的相同组件通过 Release 交叉检查，Windows x64 GNU 默认配置通过交叉检查。修正 `nix` 中只适用于 macOS 的套接字常量后，共享 Engine 通过 iOS ARM64 模拟器目标检查。Android 当次未连接真机，Windows 原生运行、原生服务端监督、Windows 加密存储与 iOS 隔离插件宿主仍待接入或验收。 [平台矩阵](../clients/platforms.md) · [nix 补丁说明](../../vendor/nix/PATCH.md)

Android CLI 子进程的原生退出观察失败时，现在会终止子进程并继续执行 join 回收。客户端按安装目录实际存在的 CLI 文件选择启动名称，并对已发现的随包二进制使用构建回执摘要核对，不再按 Windows 单独启用摘要校验。macOS 两个 Flutter 桥接回归文件共 12 项通过。跨平台构建脚本已加入 Android、Windows、Linux 和 iOS 的随包 CLI 启动、交接和通道回归，尚未由这些目标构建作业复验。本机没有连接 Android 设备，Android 原生流程和等待失败分支尚未在真机验证。 [Android 进程适配](../../apps/ekdys-client/android/app/src/main/kotlin/com/benfach/ekdys/client/PluginRuntime.kt) · [客户端启动入口](../../apps/ekdys-client/lib/main.dart) · [跨平台构建](../../scripts/build/client_ci.py)

Windows CLI 的本地插件存储现在复用共享路径预算，按安装摘要选择 `data.enc`／`cache.enc`，使用当前用户私有 ACL、无 reparse point 目录／文件及单硬链接核验，统计仅读取文件元数据；清理只删除所选固定文件。相同包摘要范围、固定文件名和错误行为与 Unix 适配共用。Windows 目标的 CLI 及对应原生测试夹具已通过交叉编译，Windows 专项清理用例已加入安装验收作业，等待原生运行。原有 Unix 清理用例通过。 [存储契约](../contracts/host/client-ui.md#交互与失效) · [平台矩阵](../clients/platforms.md#客户端目标矩阵)

服务端受信启动配置省略 `bindAddress` 时，绑定 IPv4 路由选出的单个 RFC 1918 地址。路由无可用私网源地址时拒绝启动。显式配置可指定私网地址或 `127.0.0.1`。macOS ARM64 的绑定策略和配置回归共 4 项通过。真实局域网生命周期和账号会话回归共 8 项通过。聊天集成使用证书 IP SAN 和客户端验证，经同一私网地址完成收发与 SQLCipher 重启恢复。Windows x64 GNU 交叉检查实际编译了锁定的 `mio 1.2.5`。Windows 原生及跨设备局域网联调另行取证。 [启动配置](../../apps/ekdys-server/src/startup_config.rs) · [验证规范](verification.md#验证节奏)

macOS ARM64 同机私网双会话测量使用优化级别 3 的开发构建。600 轮中完成全部 1,200 次 Ping 和 600 次消息交付。Ping p99 为 12.489 ms。两发送方交付 p99 分别为 23.651 ms 和 35.167 ms，最大值分别为 124.138 ms 和 216.099 ms。8 个样本超过 25 ms，测量失败。最高样本在客户端发起前已迟到 110.923 ms，另有样本的主要耗时出现在客户端写完至接收回执之间。进程树最大采样 RSS 为 11,264 KiB。原始结果保存在 `.cache/performance/server-lan-600-20261210.json`。按固定到达时刻计量的先前 120 轮中也有一个 46.992 ms 样本。 [局域网会话测量](verification.md#局域网会话测量)

真实 QuickJS worker 的 3 项协议回归在 macOS ARM64 通过。新增用例确认 JS 看不到文件、进程、模块加载及网络全局接口，超时返回 VM 的固定错误，执行器观察到响应结束并完成清理。后续调用没有读到上一轮的合成标记。此回归的证据范围为 JS 能力和进程生命周期。macOS App Sandbox 签发产物与 Linux 系统调用过滤沿各自验收入口取证。 [Worker 契约](../contracts/host/worker.md)

macOS 原生监督预检在普通开发构建和优化开发构建中均触及原有 30 秒就绪期限。诊断确认了恢复与维护以及 9 个原生聊天操作成功，超时点在其后、管理员测试夹具发布就绪回执之前。未归因的耗时继续保留。超时结束时现在显式关闭测试子进程的诊断管道。 [聊天验收](../../plugins/chat-ts/test/integration/README.md#半小时手工验收)

执行层的进程转储保护现已按目标 OS 收口，Unix 保持 `RLIMIT_CORE=0` 的设置与回读，Windows 在读取进程参数前设置并回读 WER 的无堆／无 crash／hang snapshot 标志。CLI、Server、JS worker 与可选 media worker 入口共用同一函数，删除 Windows GUI 管道重复设置。Windows x64 GNU CLI／worker／Server及原生插件存储测试编译通过。Windows WER 真机回读、插件存储运行及 installer CI 的新测试尚未执行。 [进程入口](../../crates/ekdys-executor/src/process_dumps.rs) · [Worker 契约](../contracts/host/worker.md)

Windows Flutter 运行器接入当前用户私有的继承管道，异步交付读写和退出回执。运行器持有并回收 CLI 进程树，CLI 继续负责授权及隔离 worker。Windows x64 的运行器及桥接入口通过交叉语法检查，CLI、worker 和服务端通过 Rust 目标检查。安装作业检查安装目录内 CLI 的启动、窗口复用和关闭回收。完整插件流程、Windows 性能及长期会话待原生实测。 [客户端契约](../contracts/host/client-ui.md#平台与验证)

Windows 存储回归使用合成目录和文件字节，只验证私有 ACL、固定路径统计、同账号相同摘要及类别隔离、硬链接拒绝和定向删除；本机未运行该 Windows 测试，需等待已接入的 Windows 验收作业。CLI 当前没有把客户端插件业务写入 `data.enc`／`cache.enc` 的可用接口，因此没有新增本地业务明文写入或解密通路。固定扩展名与私有 ACL 不能代替未来记录 writer 对认证加密封套和独立密钥的执行。 [插件存储契约](../contracts/host/client-ui.md#管理页工作区与外壳贡献)

同一 macOS ARM64 主机以 Debug 产物交替比较空插件库 `plugin_list` 往返，每个版本 12 批、24,000 次请求。复测中位延迟由 57.292 µs 降至 52.791 µs，RSS 中位数由 5.812 MiB 降至 5.641 MiB，p99 由 222.667 µs 升至 228.542 µs，握手由 7.348 ms 升至 7.771 ms。上一轮 p99 由 244.917 µs 升至 399.250 µs。跨轮结果仍有差异，长期多会话、移动设备资源与性能无回退要求仍待验。 [性能基线](verification.md#性能基线)

Windows 与 Linux 沿现有桌面拖放入口接入会话附件。两端用同一套路径类型规则，Flutter 复用文件选择的读取预算、插件格式策略、收件人和发送确认。发送候选接收校验后原缓冲的所有权，省去一次整附件拷贝，取消和会话失效时继续清零。Windows x64、Linux ARM64 原生适配交叉检查及合成路径类型检查通过。细化的 Flutter 测试已进入两端客户端作业，实际 Explorer／Wayland／X11 拖放待对应桌面验收。 [客户端契约](../contracts/host/client-ui.md#交互与失效) · [平台矩阵](../clients/platforms.md#客户端目标矩阵)

首轮构建因测试夹具的 Dart `use_super_parameters` 检查失败，后续附件确认测试在文件读取后的异步回调完成前作出断言。修正提交 `4b81318` 后，本机两个相关 Flutter 测试文件共 75 项通过。GitHub 的 Windows、Linux、macOS、Android 和 iOS 客户端构建全部通过。同一 macOS ARM64 主机以 `clang++ -O2` 测量 Linux 扩展名判断及原有整路径临时分配，前后各测六批，每批 300 万次，批次中位数从每次 77.1 ns 降至 7.4 ns。 [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/48281858244) · [Windows 作业](https://github.com/verloren-droom/Ekdys/actions/runs/48281858244/job/148226233390) · [Linux 作业](https://github.com/verloren-droom/Ekdys/actions/runs/48281858244/job/148226233199)

同一提交的 macOS 原生存储验收前七阶段通过，服务端库阶段耗时 188.585 秒，启动回归在剩余 60.155 秒时耗尽 270 秒总预算。CI 改为用同一套 `opt-level=3` 产物执行编译准备和验收，保留开发断言、溢出检查及源码行号。共享 TLS 测试夹具用 OpenSSL 一次生成密钥并签发证书，每套直连证书减少三次子进程，含中间证书的夹具减少四次。仍逐套生成身份并验证真实 TLS、证书链及撤销。本机 OpenSSL 3 用同一 CA、相同证书参数对照测试，每个方案各执行 18 次三张端证书签发，耗时中位数从 182.3 ms 降至 71.0 ms。原八阶段、串行用例、四次 Store 强制终止、十一项产物和业务期限继续适用。 [原生存储失败作业](https://github.com/verloren-droom/Ekdys/actions/runs/48281858232/job/148226231880) · [验证规范](verification.md#验证节奏)

修复提交 `40047bb` 的 GitHub 产品检查与五端客户端构建均通过。macOS 原生存储验收报告总耗时 242.032 秒，八阶段、四次 Store 强制终止和十一项可执行产物均已核对。服务端库阶段耗时 160.148 秒。本机同配置验收曾在该阶段复现 worker 交换超时，完整请求已写入且一秒内未收到响应。该独立问题仍待查明。 [产品检查](https://github.com/verloren-droom/Ekdys/actions/runs/48288533164) · [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/48288532865)

账号注销界面以合成账号验证。入口随账号页正文滚动，确认弹窗展示服务器和稳定 ID，换号后旧确认失效。生产入口待服务端按账号清理、插件归属预检、不可复用 ID 及恢复验证接通后开放。聊天的群主转让前置条件与历史显示由插件负责。 [账号注销](../product/accounts.md#普通账号主动注销) · [聊天插件契约](../../plugins/chat-ts/docs/protocol.md#账号注销时的聊天数据)

此前聊天插件已在新写入的服务端附件分片保存所属账号，当时对既有分片沿原批次校验读取。旧槽位已复用且无同代次归属证据的分片仍待对账，不能从当前批次推断旧内容的账号。聊天包构建和上传、下载、错归属拒绝及当时的旧格式读取回归通过，SDK 89 项通过。本轮统一为带归属的分片格式，未来代次或无归属分片保持原值并拒绝读写。聊天包构建回归已验证。 [附件归属](../../plugins/chat-ts/docs/protocol.md#账号注销时的聊天数据)

顶层插件入口的长按／鼠标次键菜单加入启用、禁用和已受理视图声明的快捷动作。聊天插件声明创建群聊和好友申请，添加好友留在会话列表工具栏。macOS 的 Flutter 回归 81 项通过，覆盖启停、拒绝过期快捷动作、原拖动行为及附件加号。CLI 控件回归 19 项、SDK 90 项和聊天包验证通过。截图由 Flutter 实际渲染，使用合成会话和附件策略。 [客户端交互](../contracts/host/client-ui.md#管理页工作区与外壳贡献) · [控件契约](../contracts/host/widgets.md)

共享 Engine 的事件操作移出 Unix 编译限制，存储、上传和发布按 `sqlcipher` 功能选择。CLI 图形握手接收已验证的审批存储，服务端和供钥程序共用匿名秘密输入适配。CLI 图形测试 14 项及实际审批通道 3 项、服务端签名与供钥相关 5 项及对端事件 2 项通过。启动组曾复现一秒 worker 交换超时，原期限单独复验通过。Windows x64 默认配置交叉检查、Linux x64／Android arm64／iOS arm64 模拟器的 `ekdys-core` 交叉检查，以及 macOS 上 SQLCipher 与媒体功能的编译检查通过。Windows 持续图形通道、服务监督、存储适配和实机运行仍待接入或验证。 [架构边界](../architecture/overview.md#技术实现与替换边界) · [平台矩阵](../clients/platforms.md)

Linux 桌面插件的前台通知按钮已接入现有 Freedesktop 通知服务。通知仍由受信 CLI 按当前插件权限、动作和期限复核，并使用客户端生成的通用文案。512 MiB ARM64 Linux 虚拟机使用实际 D-Bus 与合成通知服务验证了服务发现、投递、点击、应用提醒与插件类别隔离、同类替换、在途上限、取消范围、超时清理和服务重新出现后的恢复。Linux Runner 通过交叉语法检查。Flutter 全套 209 项通过，包含真实 CLI 和 worker 的设备回归。桌面呈现及窗口交互待验。 [插件设备操作](../clients/platforms.md#插件设备操作) · [通知契约](../contracts/host/client-ui.md#服务器配置与登录)

GitHub Linux 客户端构建在依赖准备阶段耗尽 45 分钟。Rust 工具链安装、APT 索引刷新均已完成。APT 从运行器配置的 Ubuntu 区域镜像下载依赖时持续缓慢并多次重试，直到取消前才切到 Ubuntu 官方归档。构建任务改为仅使用当前任务内生成的 Ubuntu 官方 HTTPS 软件源，沿用 Ubuntu 归档签名校验，省略翻译索引和推荐包。Rust 工具链、索引和依赖安装各保留独立期限和阶段日志。 [失败的 Linux 构建](https://github.com/verloren-droom/Ekdys/actions/runs/48105997481/job/147617778166)

防窥设置已改为在启动时查询原生窗口能力，并在首帧前恢复选择。Windows 检查桌面合成，iOS 报告场景遮挡。原生恢复失败时客户端仍能启动，保留用户选择并显示未确认状态。Flutter 客户端全套通过 208 项，按条件跳过的聊天插件用例补齐夹具后单独通过。macOS 与 iOS 模拟器目标 Swift 类型检查、Android 应用 Kotlin 类型检查和 Windows x64 Runner C++ 交叉语法检查通过。GitHub 五端客户端构建通过。各系统的实际捕获效果另验。 [防窥设置](../contracts/host/client-ui.md#应用设置) · [GitHub 构建](https://github.com/verloren-droom/Ekdys/actions/runs/48097909044)

GitHub 原生构建的 macOS 格式失败已用固定 Dart 工具链修正，复验成功生成安装包。同轮 Windows 已完成 MSVC 链接及安装器构建，随包 CLI 的七项原生定向测试通过。安装后 Flutter 测试此前从源码目录读取占位回执，现改为在执行测试时加载已安装包的原始回执并在测试后恢复源码资产。匹配实际 CLI 摘要的八项 Flutter 回归在本机通过，Windows 安装后全流程另验。 [macOS 构建](https://github.com/verloren-droom/Ekdys/actions/runs/48022717931/job/147327573449) · [Windows 构建](https://github.com/verloren-droom/Ekdys/actions/runs/48022717931/job/147327573377)

Linux GTK 新增单件文件管理器拖放，复用主题、公开服务器配置和插件确认。Linux arm64 GTK Runner 与拖放适配交叉编译通过，Flutter 4 项专项通过，含目录路径进入现有安装确认及 CLI 验证入口。Wayland／X11 实际拖放行为待验。 [客户端契约](../contracts/host/client-ui.md)

Android 的公告后台检查沿 Activity 及当前账号连接生命周期运行。账号恢复票据使用服务端原会话期限，默认 15 分钟。系统周期任务可能晚于该期限，开机任务因此不能作为冷启动后的账号恢复保证。重启、进程回收后的后台公告交付仍待接入具备独立限定授权的通知链路。 [客户端契约](../contracts/host/client-ui.md#服务器配置与登录)

### 桌面能力与进程退出复验（2026-12-08）

Windows x64 与 Linux arm64 的附件剪贴板适配及各自 Runner 接入使用 Flutter 原生头文件交叉编译通过。ASan 与 UBSan 检查覆盖最大附件和文件名、截断、伪造长度以及 Windows 分配器尾部填充。Windows 和 Linux 均沿工作区已有的大小限制、预览和确认流程。共享 Flutter 的键盘、文件选择、网络策略、同步及界面专项 79 项通过。Windows 剪贴板的实机行为、Linux 的 Wayland／X11 图形运行，以及两端尚缺的受保护账号接入分别保留验收。 [平台矩阵](../clients/platforms.md#客户端目标矩阵) · [附件剪贴板契约](../contracts/host/client-ui.md#系统文件选择与审阅)

后续工作区复验在固定 180 秒 Rust 聚合期限到达后，使用同次构建补跑余下步骤，启动套件有七项预期 worker 退出的用例报告一秒交换超时。已撤回按需注册 kqueue 和根据空通知跳过轮询两项优化，恢复写请求前登记退出通知和每轮非阻塞复查。执行器 62 项测试通过，3 项按条件忽略。原启动套件串行复验 83 项通过，17 项按条件忽略，另有 1 项签名配置更新后启动的用例仍触发一秒交换超时，夹具未写出启动或目录标记。根因仍未确定。下方两份容量矩阵和系统调用计数记录的是撤回前的版本。 [执行边界](../contracts/host/worker.md)

撤回后的容量轮次 `20261208T073956196529Z-capacity.json` 执行 30 项，19 项通过。生产源码摘要一致，采集期间工作目录新增独立签名脚本，消费者快照核验失败，整轮仅作诊断。六轮正常混合负载的 3,462 次请求均完成，294 次高于 25 ms，最大 418.640 ms。五轮持续 worker／控件负载共报告 9 次 VM 超时，均为已返回 VM 错误帧的 `deadline_exceeded`。 [性能基线](verification.md#性能基线)

独立 Release 诊断比较 worker 求值阶段的 CPU 与墙钟。原负载四轮 23,841 次请求及额外 CPU 争用诊断两轮 11,040 次请求均未复现 VM 超时。一条成功请求的求值区间为 52.528 ms，进程 CPU 为 0.927 ms。该样本说明墙钟长尾可包含大量非 CPU 时间，九条原失败没有同口径 CPU 采样，具体原因尚未确定。

QuickJS 在初始化和原生执行阶段完成时及时复核原 100 ms 期限。已逾期的调用停止进入下一段源码、处理器或输出工作，初始化失败归类也复核原期限。内存、输出、授权及宿主一秒期限保持原预算。Release 中 22 项 VM 测试和 4 项 worker 测试通过，6 项按条件跳过。 [VM 执行契约](../contracts/host/worker.md#截止取消与回收)

使用新 Release worker 和原测试执行器复验三轮 worker、三轮控件的 60 秒负载。五轮完成，共 29,890 次调用，均成功，最大 291.325 ms。一轮在进入负载前的检查调用中触发宿主一秒交换超时，190 字节请求已写完，未收到首字节，生产负载未开始。整组无 VM 超时复现，尚不能关闭历史 VM 偶发失败或性能目标。所有轮次均完成进程回收。

### 上传选择器与跨会话等待（2026-12-08）

以旧 Release 实际运行两轮带轨迹的混合持续负载，各完成 977 次。第一轮最慢为 104.085 ms，同一计划时刻两主体在发出消息前后已耗时约 62–63 ms，随后两个范围选择器分别占约 35.7、36.4 ms。第一轮上传开始同时在 actor 内同步等待约 9.1 ms，另一主体的请求已经入站，要等到约 10.2 ms 后才开始；第二轮峰值为 21.784 ms。已有同步屏障会延迟邻近请求，但两次轨迹不足以解释全部历史峰值。

上传开始和末片选择器现复用两个原有计算槽。每主体至多一项，上传正文留在 actor，且不跨计算持有 Store 事务。完成按准入顺序，仍用 begin 原绝对期限；最终 COMMIT 准入前复核所属连接、当前权威、Host 票据和政策限额。部署文件大小政策的同一共享锁从最终复核持有到提交，省去一次读取。 [数据选择调度](../contracts/host/events.md#数据选择的有界调度) · [上传契约](../contracts/host/storage.md#有界暂存与一次提交的分段上传)

SQLCipher 构建的全目标严格 Clippy 与上传相关 15 项 Release 回归通过。门控测试确认另一主体可在上传开始和末片求值尚未完成时先执行纯计算，同时回执及 Store 提交保持准入顺序。原真实 TLS、超时、撤权、无效片和 CAS 失败后的恢复用例继续通过。新增回归验证最终当前权威拒绝会回滚尚未提交的事务。

Release 容量矩阵 `20261208T064433120070Z-capacity.json` 完整执行 30 项，通过 28 项。worker 的标准、压力和持续负载各三轮均通过，上一版的一秒无首字节失败在本次原矩阵未复现。标准混合三轮最大值为 16.263、16.018、14.612 ms，持续混合三轮为 75.649、18.037、106.640 ms。六轮共 3,462 次全部成功，其中 9 次超过 25 ms。八并发小 worker 吞吐为 517.1、713.9、631.9 次／秒。未观察到稳定吞吐收益或严格端到端达标。改前另做的六轮 worker 诊断有一次已经返回错误帧的 100 ms VM 超时，未捕获无首字节异常。

单独开启轨迹的一轮复验中，约 30 秒时上传开始至结果用时 9.999 ms，另一主体在上传计算未结束时已由 actor 接纳，距上传开始约 1.612 ms。该诊断仍有一对范围读取晚至 149.567／153.233 ms；两条在计划时刻后约 2.8 ms 已发送，执行器耗时 101.004／132.857 ms。此诊断与关闭轨迹的验收独立。

### Worker 就绪等待复验（2026-12-08）

在前一版 Release 上补作一次带分段计时的原 60 秒混合负载，两主体共 977 次成功。最慢四条均为事件发布，分别集中在同两次计划发送时刻。其中一对在等待返回时已晚约 33 ms，另一对在 TLS 发包期间又经过 27.933／31.079 ms；四条请求的 actor 业务处理耗时约 0.6–1.2 ms。该轮峰值 38.424 ms，仍超过 25 ms。此诊断保留首样本、客户端发包前的延迟和完整业务收尾。系统唤醒、网络写入和实际执行的风险仍需与关闭计时的原容量结果一起判断。

这一历史候选在同步交换首次无进展时创建 kqueue，并尝试在 socket 与退出通知均已登记时跳过空等待后的探测。执行器定向 32 项通过、3 项按原条件忽略，全部目标的严格 Clippy 通过。后续启动回归发现退出误报，相关优化已撤回。 [执行边界](../contracts/host/worker.md)

用同一 EOF 后子进程尚存活的合成回归做六轮正反顺序交替对照，每次均触发原截止时间、通过原回收断言。在 250–750 ms 区间外部观察父进程的 Unix 系统调用，六轮差值的中位数从 727 次降至 364 次。原始样本在 `dec08-eof-readiness-syscalls.json`。这项对照量化固定空等待开销。

新 Release 容量矩阵 `20261208T054741065752Z-capacity.json` 用与前版相同环境和验收口径完成 30 项，通过 28 项。混合标准三轮最大值分别为 17.272、18.576、16.153 ms；60 秒持续负载三轮最大值为 18.168、119.912、19.138 ms。混合标准和持续负载共 3,462 次，全部成功，5 次超过 25 ms，集中在持续负载第二轮。两主体在约 30.375 秒附近同时出现回执延迟，该轮全部回收和恢复证据保留。控件九轮、混合过载三轮、初始化、网络及 peers 均通过。八并发小 worker 吞吐为 583.7、573.4、524.0 次／秒，低于前版 848.9、834.7、664.8 次／秒。

worker 标准固定到达第一轮仍出现一次一秒交换超时。请求在 20.957 ms 写完，原期限内一直未观察到首字节或子进程退出。独立诊断在同一合成负载中观察到 2,421 个子进程，均未达到预定的卡住栈采样时点。所有请求 25 ms、10 ms 优化目标及接近硬件极限仍未验收。

Rust 1.99.1 与 Node 24.22.2 的默认工作区验收通过格式、全目标严格 Clippy、TypeScript SDK、47 个 peers 用例和服务端 537 项测试，在启动集成测试阶段达到 Rust 聚合 180 秒时限。使用同次构建的测试程序补完余下 17 个步骤，含 84 项启动测试、245 项 Python 工具测试和 162 份文档校验，全部通过。容量对照两次均用 Node 20.17.0 以对应同机报告，工作区按仓库指定版本验收。

### 管理员网络策略、多会话与性能复验（2026-12-08）

管理员可配置 IPv4 地址或 CIDR 黑白名单、单 IP 限额，以及有限或无限制的总连接数。各业务监听器共享所在进程的计数。已连接的套接字持有独立配额，释放配额不等待策略文件 I/O。设置在写锁内核对修订，管理员显式确认已发布的修订时可补齐中断的首次持久标记。账号详情按所选用户索引在线连接，返回活动连接数和至多八个来源地址。 [准入与用户详情](../contracts/host/accounts.md#网络准入与在线用户详情)

模拟 24 小时内，12 秒节拍发起 7,200 次同步，停止时尚未结束的最后一次失效。真实回环 TLS 账号连接专项首轮用时 79.06 秒。冻结版本以本轮 Release CLI 验证实际空闲 90 秒后在同一条连接上再次核验身份，并运行双插件会话并行、暂停、重开及隔离用例；两项均通过，总用时 94.15 秒。Flutter 按原生能力启用账号入口和附件剪贴板，复制前核对系统报告的上限。Flutter 全套 191 项通过、16 项按条件跳过。 [多工作区同步](../contracts/host/client-ui.md#多工作区同步)

改前完整容量矩阵 `20261208T033219609908Z-capacity.json` 共 30 项、25 项通过。worker 标准负载一轮遇到 100 ms VM 期限；混合标准及持续负载有 4 轮单次超过 25 ms，峰值 169.021 ms。带诊断的独立 60 秒持续负载保留 977 条请求，两个主体最慢分别为 85.423 与 85.138 ms，对应执行器耗时 74.071 与 79.991 ms。两次执行器等待覆盖启动、求值和回收，不能由业务收尾或单一系统原因解释。QuickJS 单次 VM 的中断、输出配额和恢复期限状态已移至同一线程的局部共享所有者。 [执行边界](../contracts/host/worker.md)

冻结后的 Release 矩阵 `20261208T045654950854Z-capacity.json` 关闭请求追踪、保留首样本，30 项通过 20 项。混合标准三轮的单次最大值为 45.703、22.460、25.405 ms；持续负载三轮为 245.563、77.333、47.870 ms。六轮两个主体计划 3,462 次，成功 3,461 次、明确拒绝一次 LZ4 范围读取、结果未知零次；成功请求中 31 次超过 25 ms。持续负载首轮第二个主体 P99 为 126.167 ms。三轮八并发小 worker 各完成 256/256 次，吞吐 848.9、834.7、664.8 次/秒；相同基准内的固定到达负载另有一次 worker 交换超时。控件有三轮各出现一次 VM 超时。peers 适配套件一轮在原期限内未进入预期的授权回调，网络套件、16 次初始化与三轮混合过载通过。

worker 交换超时时，执行器已在 14.243 ms 写完 190 字节，638 次等待共耗时 979.463 ms，到一秒期限仍未观察到响应字节或子进程退出。另一次只观测同一标准负载直接子进程的诊断覆盖 2,479 个实例，37 个观测跨度至少 25 ms、最大 155.77 ms；该轮正常调用通过。进程采样与单请求没有共同 ID，这次诊断不能给原超时指定根因。端到端 25 ms 门槛、10 ms 优化目标及接近硬件极限的结论仍待满足。

当前默认完整工作区计划通过格式、Clippy、89 项 SDK 测试及服务端 537 项测试等阶段，在运行 Rust 启动集成测试时超过聚合的 180 秒期限。随后单独跑完启动测试（84 项通过、17 项显式忽略）、其余 Rust 测试与文档测试、245 项 Python 工具测试、CLI 的 JS／TS 插件和控件夹具、162 份文档检查。peers 中未进入授权回调的用例沿原时限单独通过。macOS Runner 的全部 Swift 源码通过类型检查，Android Runner 的 Kotlin 源码以 Android 34、对应版本的 Flutter embedding 及实际生成的资源 ID 编译通过。跨系统实机会话和多日连续运行仍待验证。

### 设备能力、资源所有权与热路径（2026-12-08）

Flutter 主窗口和托盘共用一份键盘状态。五端原生适配报告系统可见的键盘和设备变化，移除最后一个键盘会关闭键位编辑。目录选择、拖放、独立窗口、登录启动、审阅写回和托盘按各自适配的能力决定入口。文件选择器取消后即结束，本机原生方式缺失时才使用共享选择器。macOS 审阅写入持有原文档授权直到写入结束，同一凭据同时只接受一次写入。Flutter 静态分析通过，测试 187 项通过、16 项按条件跳过，含连续 200 次托盘更新只提交首末两份配置。先前的模拟时钟用例曾在十分钟超时；调整为以实际 I/O 时钟验证原生产期限后通过。macOS 和 iOS Runner Swift 源码类型检查、Linux arm64 与 Windows x64 相关 C++ 编译单元语法检查通过。五端实机设备热插拔和系统桌面行为待验。 [客户端交互](../contracts/host/client-ui.md) · [平台矩阵](../clients/platforms.md)

HTTPS 分块解析复用原有的 8 KiB 响应头缓冲。计数读取器收到 2,048 个一字节分块时，底层读取从 9,432 次降至 4 次，完整正文和最终 EOF 仍逐项核验。worker 含头总长不超过 4 KiB 的响应在首读缓冲内完成，4,097 B 起迁移一次。分片、小帧零额外堆分配、尾随数据和 EOF 回归通过。容量测试从本次 Cargo 构建收据定位可执行文件，单独目标目录也能选中相应 worker。 [执行契约](../contracts/host/worker.md)

M1 Pro 上 Release 帧编码每种方式保留 100 个样本。6,357,056 B 重转义帧的 P50／P99 由 22.587／33.155 ms 降到 18.288／26.144 ms，最大值 31.059 ms。预知精确长度的编码参考为 16.998／26.923 ms，仅复制并清零为 3.814／6.370 ms。1,114,176 B 普通帧的 P50／P99 从 1.136／2.212 ms 变为 1.257／2.384 ms。首轮真实 worker 标准负载三轮在并发 8 各完成 256/256 次，吞吐依次为 866.9、869.4、601.2 次/秒（收据 `20261208T024514313732Z-worker-standard.json`）。小响应接收优化和整条混合业务路径另行计量。

首轮完整工作区检查通过。保留前序 750 ms worker 故障路径失败和 Rust 测试阶段 180 秒超时的记录。第二轮首次完整运行中新增 Rust 回归通过，整套在 startup 集成测试期间超过 180 秒。随后冻结代码并串行运行原完整计划通过，包括服务端 532 项、peer CLI 47 项、监督 22 项、SDK 89 项、Python 工具 245 项和文档 162 份。

长会话专项修复了多个工作区收到同一个释放通知后争用账号通道的竞态。工作区同步沿固定节拍运行，慢请求跨过下一节拍时至多保留当前一轮。已认证连接的空闲状态与命令截止时间独立表示。 [多工作区同步](../contracts/host/client-ui.md#多工作区同步)

更新弹窗直接显示发布描述。同版下载、窄屏确认和流式下载通过 Flutter 定向回归，下载进度按已收字节计算。正式及预览发布说明从标签对应的更新日志生成。管理员监督进程可显式接入签名安装，检查并更新已停止的应用服务。远程生产更新仍需适用目标的正式签发和实机验证。 [更新日志](../../CHANGELOG.md) · [更新入口](updates.md)

0.1.1 公开发行已将 Windows 和 macOS 的客户端 ZIP 撤下，改用安装 EXE 和 DMG。后续正式版和预览版共用相同的安装格式，客户端更新按标签匹配对应文件。 [0.1.1 发行](https://github.com/verloren-droom/Ekdys/releases/tag/v0.1.1)

Windows 构建任务编译同一工作区的 CLI 和 worker，检查 CLI 的版本与目标架构、本地包检查对目录联接的拒绝，以及隔离适配完成前的 worker 拒绝状态。Windows 2025 已编译两项程序，本次任务修复构建信息校验对检出换行格式的依赖。图形运行时资格见[平台矩阵](../clients/platforms.md#客户端目标矩阵)。 [MSVC 构建记录](https://github.com/verloren-droom/Ekdys/actions/runs/47770788457/job/146466638992)

### Windows 正式安装包签名（2026-12-08）

正式签名入口兼容 Windows PowerShell 5.1 和 PowerShell 7，使用当前用户证书库中按 SHA-256 选定的发布证书。签名前核验代码签名证书链和随包程序摘要，验签后交付带时间戳的安装 EXE。macOS 上使用 PowerShell 解析器验证语法，定向验证了非 Windows 拒绝、证书指纹、自签名证书拒绝和摘要回写。Windows PowerShell 5.1 与正式签名证书的实机签验待完成。完整工作区检查复现 worker 监督用例超时，同一用例按原期限单独通过。 [签名命令](updates.md#windows-签名归档)

### Windows 插件更新查询（2026-12-08）

随包 CLI 支持查询无安装收据的构建目录。候选来源与包校验复用 Unix 实现。Unix 用同一目录句柄读取包和验证安装收据，Windows 遇到收据路径会在联网前拒绝。macOS 定向检查 89 项通过。Windows x64 GNU CLI、worker 和测试程序交叉构建通过，包库的 Windows 严格 Clippy 检查通过。CLI 的 Windows 严格 Clippy 仍受 executor 和 update 库的既有未使用代码告警阻塞。安装工作流已加入随包 CLI 回归，待 Windows 原生运行。完整工作区检查复现 peer 异步插件测试的 worker 请求校验超时，同一用例按原期限单独复验通过。 [更新查询命令](../contracts/host/package-sources.md#终端使用)

本地插件检查结果接入共享「检查更新」弹窗。CLI 在联网前核对刚才所见的包摘要，关闭弹窗会取消查询。macOS Flutter 3.50.1 静态分析通过，测试 176 项通过、16 项按条件跳过，含实际 CLI 的字节变更拒绝及恢复。插件 CLI 定向回归 7 项通过。Windows x64 GNU CLI、worker 和测试程序交叉构建通过，安装工作流已加入图形交互及实际 CLI 回归。两次完整工作区检查分别遇到 TypeScript 夹具的 100 毫秒超时和 worker 写入时限用例断言失败，两项均按原时限单独复验通过。 [本地插件检查契约](../contracts/host/client-ui.md)

### Windows 插件发布核验（2026-12-08）

随包 CLI 支持用独立选择的发布记录核验插件目录和 tar.gz 归档。发布记录、归档及公开服务器配置共用公开文件打开规则。macOS 定向检查 99 项通过，覆盖中文路径、签名和摘要不匹配、发布序号、撤销、超限、链接拒绝及修正后的重验。Windows x64 CLI、worker 和测试程序交叉构建通过，安装工作流已加入随包 CLI 的同组验证，待原生运行。完整工作区检查再次在 peer 异步插件测试超时，本次诊断为 worker 响应校验阶段。该项单独复验通过，整套超时原因待确认。 [核验命令](../contracts/host/package-sources.md#终端使用)

### Windows 安装与 Linux 构建（2026-12-09）

插件库在更新和卸载内部持有精确摘要的独占租约，直到目录选择及旧包回收完成。持有共享租约的同一插件可同时有多个工作区，另一个插件可独立打开。租约冲突在发布候选或撤销许可前拒绝，最后一个工作区释放后可以继续更新。Unix 保留原目录锁，Windows 用 NTFS 目录句柄实现；工作区打开缺失库时不会创建目录。macOS 本地 CLI 单元和保护审批集成测试共 70 项通过，Windows x64 GNU 交叉检查通过。原生 Windows 事务由客户端安装作业验收，图形启动和审批保管仍需接入。 [租约契约](../contracts/host/package-sources.md#客户端插件更新)

提交 `eae0cac` 的五端客户端作业均通过。Windows x64 原生作业验证同包租约冲突、不同包并行读取及释放后恢复事务。Ubuntu 产品作业的保护审批测试在模拟工作区关闭后立即清缓存时返回异常。Unix 工作区释放现显式解锁，并用保留的描述符副本验证锁立即释放。测试夹具也显式结束其自己持有的锁。 [五端客户端作业](https://github.com/verloren-droom/Ekdys/actions/runs/48257862288) · [Ubuntu 原失败](https://github.com/verloren-droom/Ekdys/actions/runs/48257862501/job/148143956583)

修正提交 `950da13` 的 macOS 定向验证 71 项通过，五端客户端作业及 Ubuntu、macOS 常规产品作业通过。同轮独立 macOS SQLCipher 恢复作业在 WSS 空闲上传用例收到 `request_expired`，预期为 `upload_missing`，待按原一秒上传期限核对清理与追加请求的处理次序。 [客户端复验](https://github.com/verloren-droom/Ekdys/actions/runs/48260406726) · [产品复验](https://github.com/verloren-droom/Ekdys/actions/runs/48260406769) · [原生存储日志](https://github.com/verloren-droom/Ekdys/actions/runs/48260406769/job/148152704287)

Rust CLI 将帧长度、请求会话与顺序、补充数据读取移到共享层。Unix 管道只负责端点校验、非阻塞读写、等待和断线观察。通道先尝试 I/O，数据尚未到达或输出背压时再等待。macOS 定向验证 74 项通过，含同一帧的部分输入期限、写端背压、断线及保护审批流程。Windows x64 GNU 测试目标交叉检查通过。Windows 安装作业已加入共享帧层测试，图形运行仍依赖 Windows 通道和权限保管适配。 [通道契约](../contracts/host/client-ui.md#所有权与通道)

同机 Debug CLI 用匿名管道交替测量改动前后各 6 批，每批在一个会话连续往返 20,000 次。请求为未配置插件库时的 `plugin_list`，每次核对受限回执，统计包含首样本。改动前后往返 p99 分别为 223.3 µs 和 204.3 µs，子进程 CPU 每请求为 32.2 µs 和 29.7 µs。该负载仅覆盖本地协议往返，完整插件、长时间运行并发和低配设备的性能资格按原计划验收。

Rust 插件库的顺序、去重、读取、更新和卸载流程已从 Unix 图形桥接移到独立模块。提交 `112340d` 的 Windows x64 安装作业通过同一库的原生 NTFS 目录事务测试，覆盖独占选库、取消、顺序重读、替换和卸载。macOS 定向测试 99 项通过，含实际 CLI 的授权和存储回归。图形桥接仍需接入受控通道、工作区锁及权限保管。 [Windows 安装作业](https://github.com/verloren-droom/Ekdys/actions/runs/48243870977/job/148097385683) · [插件包来源](../contracts/host/package-sources.md)

Linux 客户端构建曾在区域镜像下载系统依赖时耗尽 GitHub 任务时间。改用经 Ubuntu 归档签名验证的官方 HTTPS 源，分别限制索引更新和安装阶段，并关闭非必需下载。修复提交的 Linux 作业完成依赖准备、客户端打包及随包 CLI、worker 和 server 验证。 [原失败作业](https://github.com/verloren-droom/Ekdys/actions/runs/48105997481/job/147617778166) · [修复后的 Linux 作业](https://github.com/verloren-droom/Ekdys/actions/runs/48222863879/job/148027187020)

Windows 随包 CLI 接入已核验插件的私有 NTFS 目录发布及安装收据读取，复用目录、归档、独立发布记录与 GitHub 固定坐标的现有校验。安装工作流覆盖中文路径、目录和归档、签名、摘要不匹配、父目录 ACL 及重解析点拒绝、拒绝覆盖及重新读取收据。正式图形插件库继续取决于受控 CLI 通道、目录选择事务与授权保管。 [包来源契约](../contracts/host/package-sources.md#发布失败与对账) · [Windows 验收](../clients/platforms.md#windows-x64-正式版验收)

Rust 托管插件读取已移出 Unix 专用范围。包摘要、资源流式校验和图标读取共用一套逻辑，共用的有界私有文件读取已接入 Windows ACL、单硬链接和重解析点检查。Windows 服务端网络库中的 TLS 私钥读取可使用此适配，服务端可执行程序的引导、凭据通道和持久事务另行验收。 [包来源契约](../contracts/host/package-sources.md#发布失败与对账)

提交 `2ee3390` 的客户端工作流通过 Windows、Linux、macOS、Android 和 iOS 作业。Windows x64 已通过原生 worker 隔离及安装验证，含目录和签名归档安装、取消清理、收据重读和保态拒绝。Linux 已通过随包 CLI、worker 和 server 传输验证。macOS 定向 Rust 回归 633 项通过。完整工作区首轮耗尽本机磁盘空间，省空间复跑在 worker 阶段达到 180 秒总时限，worker 单独复验通过。 [Windows 安装作业](https://github.com/verloren-droom/Ekdys/actions/runs/48237961441/job/148077655796) · [Linux 作业](https://github.com/verloren-droom/Ekdys/actions/runs/48237961441/job/148077655725)

### 桌面安装包（2026-12-07）

Windows 的「设置 → 连接」接入共享服务器配置页。公开 JSON 可经系统选择器或拖放导入，也可手动配置。离线校验、保存与恢复、连接检查及服务发现使用同一份 Rust 实现。一次性命令经匿名 stdin 接收公开字节，启动前比对随包 CLI 摘要。macOS 定向检查 109 项通过，覆盖公开输入边界、角色和部署校验、TLS 拒绝及服务发现。Windows x64 的 CLI、worker、测试和拖放编译单元交叉构建通过，随包 CLI 和 Flutter 设置原生回归已接入安装验证。 [客户端契约](../contracts/host/client-ui.md#服务器配置与登录)

Rust 审查移除共享配置、探测和测试入口的 Unix／Windows 组合限制。TLS 材料的有界解码在通用模块，TCP 仅在系统适配处选择实现。Unix 监听器、受保护的本地账号通道、worker 隔离和私有文件发布仍依赖各自的系统保证。正式 Windows 桌面资格见平台矩阵。 [Windows x64 验收](../clients/platforms.md#windows-x64-正式版验收)

完整工作区检查两次在 peer 异步插件测试的 worker 输入校验阶段报告超时。该项单独复验通过，单独运行整组 peer 回归时本轮代码和原提交的 47 项各自通过。整套并行运行的超时原因待确认，原期限照常用于验收。 [回归规范](verification.md#验证节奏)

Windows 随包 CLI 接入 `server check-public`，复用现有的公开配置、TLS 健康检查、普通账号及管理员探测。macOS 相关回归 108 项通过，覆盖就绪、错误证书指纹、名称、CA、证书吊销、错误协议、错误部署身份、取消和超时。Windows x64 GNU CLI 和回归程序交叉构建通过，Windows 安装验证已接入实际随包 CLI 测试，待原生执行。完整工作区复验触发已有 macOS worker 时限测试失败，分别表现为请求只写入 8192 字节和缺少夹具 PID 记录。该测试单独复验通过，同组 22 项串行复验通过，测试沿原 750 毫秒期限。 [连接契约](../contracts/host/server-connections.md#cli与健康检查)

Windows TCP 就绪等待使用 Mio 1.2.5，间接使用 Mio 要求的 windows-sys 0.61 系列稳定修订 0.61.2。已核对上游版本和制品摘要，2026-12-07 按这两个版本查询 GitHub Advisory Database 返回零条匹配。Windows 原生行为仍以安装验证为准。 [Mio 版本](https://crates.io/crates/mio/1.2.5) · [windows-sys 版本](https://crates.io/crates/windows-sys/0.61.2) · [公告查询](https://api.github.com/advisories?ecosystem=rust&affects=mio%401.2.5%2Cwindows-sys%400.61.2)

Windows 随包 CLI 接入 `package fingerprint` 和 `package verify`。目录与 tar.gz 归档的只读核验复用共享包解析，归档支持同时比对包内容和压缩文件摘要。macOS CLI 五项包集成测试及十一项命令夹具检查通过，Windows x64 GNU CLI 交叉构建通过。已在安装工作流加入 Windows 命令回归，待原生运行。 [包来源契约](../contracts/host/package-sources.md#终端使用)

Windows 主窗口按启动显示器的工作区居中，跨屏 DPI 变化时把普通窗口限制在目标工作区内。三个相关 C++ 编译单元交叉编译通过，安装工作流加入工作区边界检查。签名候选还需使用受信证书验签并验证安装。 [Windows 签名归档](updates.md#windows-签名归档)

Windows 重复启动和托盘共用窗口恢复操作。第二次启动可等待首实例创建窗口，首实例退出时可接管单实例锁。Windows x64 的四个相关 Runner 编译单元交叉编译通过，六种锁状态通过模拟验证。安装工作流已加入同时启动、最小化后恢复和托盘隐藏后恢复的检查，待 Windows 运行。 [客户端契约](../contracts/host/client-ui.md)

安装验证和制品上传使用同一套产物名称。Python 全套 245 项通过。完整工作区两次止于 macOS worker 时限测试，分别出现请求进度不足和缺少夹具 PID 记录，单独复验同一测试通过。 [发布工作流](updates.md#工作流)

Windows 本地插件检查接入随包 CLI。Windows 和 Linux 共用桌面运行时构建入口，Windows 安装包要求 CLI 和 worker 的 x64 程序与回执摘要一致。已安装的 CLI 用于验证包检查和版本，已安装的 worker 用于验证隔离不可用时拒绝执行。 [Windows 客户端预览](updates.md#linux-与-windows-客户端预览)

Windows 本地检查复用归档解析器读取 `.tar.gz`／`.tgz`，校验压缩及包内结构并展示两个摘要。安装检查增加中文路径、损坏归档拒绝及目录与归档的包摘要一致性。Windows 的 macOS 功能对照见[平台矩阵](../clients/platforms.md#客户端目标矩阵)。

Windows 本地插件检查与 macOS 安装弹窗共用可选摘要输入。提供预期摘要时，随包 CLI 在解析前核对归档，并在输出结果前核对包内容。本机 CLI 夹具和连接实际 macOS CLI 的 Dart 桥接检查通过，Windows x64 GNU CLI 交叉构建通过。Windows 原生安装验证增加目录和归档摘要复验。 [客户端契约](../contracts/host/client-ui.md)

Windows 插件管理复用 macOS 的空状态、操作位置和来源对话框。提交 `137feaf` 接入单个本地文件或目录的拖放，用于插件只读检查及主题导入。Windows x64 原生构建、安装、启动、覆盖安装和卸载通过，资源管理器中的鼠标拖放待桌面验证。`v0.1.1` 的 Windows EXE 和构建回执已原位替换。 [Windows 安装验证](https://github.com/verloren-droom/Ekdys/actions/runs/47797007959/job/146553180401) · [0.1.1 发行](https://github.com/verloren-droom/Ekdys/releases/tag/v0.1.1)

Windows x64 安装 EXE 随包提供 Visual C++ 运行库，签名输入在构建制品中单独归档。Windows 2025 构建机通过静默安装、逐文件摘要比对、从其他工作目录启动窗口和卸载。安装检查增加首次安装、自启动项的覆盖安装保留和卸载清理。受信签名身份、CLI 桥接和 worker 隔离待适配。 [Windows 验证](https://github.com/verloren-droom/Ekdys/actions/runs/47747085225/job/146391249787) · [安装器构建](updates.md#linux-与-windows-客户端预览)

提交 `46aa02b` 通过 Windows x64 原生 CLI 检查和 worker 拒绝验证，以及安装器首次安装、启动、覆盖安装保留自启动和卸载清理。同期 SQLCipher 检查发现聊天存储测试仍引用已迁移的账号 ID 解析函数。测试改用共享解析函数后，本机已重新编译 SQLCipher 服务端测试。 [Windows 复验](https://github.com/verloren-droom/Ekdys/actions/runs/47772800336/job/146473107968) · [原生存储失败记录](https://github.com/verloren-droom/Ekdys/actions/runs/47772800331/job/146473070682)

macOS 从构建 ZIP 的同一个应用生成 DMG。已用公开的 0.1.1 ARM64 归档在本机创建并挂载磁盘映像，复核 `Applications` 快捷方式和挂载后的应用签名。提交 `da6abcc` 的客户端五端构建通过，Windows EXE 与 macOS DMG 下载摘要与构建回执一致。同期原生存储验收在第八阶段达到原总时限。 [客户端构建](https://github.com/verloren-droom/Ekdys/actions/runs/47747085225) · [存储记录](https://github.com/verloren-droom/Ekdys/actions/runs/47747085299/job/146391249415)

### Windows 发行附件（2026-12-07）

客户端 0.1.1 补发同标签构建的未签名 x64 界面预览。服务端 WSL 2 x64 ZIP 封装同标签的 Linux x64 Reference 归档及部署步骤，原生适配与 WSL 2 实机部署待验。后续正式客户端发行在公开前核对 Android、iOS、macOS、Linux 和 Windows 附件。发行定向测试覆盖各平台附件齐备检查、Windows 附件摘要和 WSL 归档内容。 [客户端补发](https://github.com/verloren-droom/Ekdys/actions/runs/47740885181) · [服务端补发](https://github.com/verloren-droom/Ekdys/actions/runs/47740895129)

服务端发行已移除重复的 WSL ZIP 封装。发布入口回归核对两个平台的归档及 `server.json`，Windows x64 的 WSL 2 步骤直接使用同一份 Linux x64 归档。 [服务端部署](../../apps/ekdys-server/README.md#快速部署)

### `v0.1.1` 公开发行（2026-12-06）

Ubuntu、macOS 产品检查、原生存储、五个平台客户端构建和文档检查均通过标签源码 `ab72d54` 的主分支复验。Android 候选复跑和独立签名通过后，`v0.1.1` 以正式签名 APK、macOS ad-hoc ZIP、iOS 未签名 ZIP、三份短名回执和 SDK 公开。旧草稿附件已移除。对三份公开应用附件原位增加版本号，并核对改名前后的 GitHub 资产 ID、大小及 SHA-256。后续正式和预览附件从标签生成文件名，客户端在 18 项定向回归中验证版本化及历史附件的识别和下载。Linux 与原生 CLI／服务端按各自签发流程追加。 [正式 Release](https://github.com/verloren-droom/Ekdys/releases/tag/v0.1.1) · [公开发布运行](https://github.com/verloren-droom/Ekdys/actions/runs/47628606210)

同标签的 Linux x64 与 macOS ARM64 服务端和独立 CLI 归档已公开；`native.json` 的四项大小和 SHA-256 与 GitHub 一致。已实际检查 Android、macOS 客户端附件和 Linux 客户端候选均包含 CLI 与 worker。Release 正文保留 Apple 安装所需的签名说明，附件发布任务只上传和核验文件。原生候选复用同提交已通过的产品检查，Apple 归档由标签构建直接触发。 [原生归档发布](https://github.com/verloren-droom/Ekdys/actions/runs/47631018095)

### Android Kotlin 插件解析（2026-12-06）

`v0.1.1` 的 Android 候选运行 `47626930889` 在解析 Flutter 使用的 `org.jetbrains.kotlin.jvm:2.2.20` 插件标记时失败。Maven Central 和 Gradle Plugin Portal 均可获取该标记和对应 Kotlin Gradle 插件的 POM。公用 Android 准备保留 Maven Central 优先和两个官方源，识别 Kotlin 插件标记解析失败并沿原构建入口有界重试。 [失败运行](https://github.com/verloren-droom/Ekdys/actions/runs/47626930889)

### Android 签发与两项网络回归（2026-12-06）

Android 签名环境的两个 Secret 和证书指纹已存在。旧可复用工作流在签名任务收到空 Secret；独立的默认分支签名工作流复用精确标签的成功候选，真实运行 `47623794832` 的选择、签名及发行上传全部通过。`v0.1.1` 草稿已收到新版 Apple 归档、正式 Android APK 及三个短名 JSON。标签重新指向 `443d0d6`，旧草稿附件已移除。原生候选重跑的资格检查通过，候选构建及独立原生／Linux 签发仍待完成。 [签名工作流](../../.github/workflows/client-android-sign.yml) · [实际签名运行](https://github.com/verloren-droom/Ekdys/actions/runs/47623794832)

用户提交的两个新增日志显示 Linux 双客户端登录正常退出时收到 `current_unavailable`，以及 macOS SQLCipher 原生存储第六阶段的短背压完整数据读取超时。监督器关闭后注册、登录和当前状态复核统一处理取消类终态，监督器仍活动时独立权威失效明确失败。两个 TCP 背压测试以实际写线程准备时刻建立原期限，校验完整原负载、短等待、撤销和到期结果。本机两项背压、双客户端登录和独立权威失效测试均通过。完整本机复验另有三个历史 Worker 启动超时用例失败，分别按原期限定向复验通过；完整远端验证待新运行。 [账号入口](../contracts/host/accounts.md) · [原生存储验收](verification.md)

### 桌面窗口与发行回执（2026-12-06）

桌面主窗口使用 800×520 逻辑像素的内容最小尺寸，随显示器工作区限制调整。Flutter 仍按实际视口宽度选择导航布局。759、760、800 像素边界的 Flutter 回归通过，macOS Runner 通过 Swift 类型检查，Windows C++ 通过交叉语法检查。完整本机验证先出现磁盘不足，原生更新事务定向复验通过，随后整套复验在原 180 秒窗口内未完成。发布回执使用平台名，常规产品和文档检查仅订阅分支推送及既有显式入口。 [布局契约](../contracts/host/client-ui.md) · [发行工作流](updates.md#工作流)

GitHub Android 预览最近失败于 Gradle 插件依赖下载。共享 Android 准备按 Kotlin 依赖使用 Maven Central，保留 Gradle 插件仓库，并对已识别的下载失败做有界重试。签名环境中已有两个 Secret 及格式有效的证书指纹。此前由机器人调度的签名任务读到了指纹和别名，两个 Secret 在该运行中为空，待新标签触发的签名任务复验。 [Android 正式签名配置](updates.md#android-正式构建自动化)

### Apple 归档与第一方插件发行（2026-12-06）

当前产品 Release 的 Apple 附件由同一正式标签的客户端 CI 提供。macOS 使用 ad-hoc 签名的 ARM64 ZIP，iOS 使用需另行签名的 ARM64 `.app` ZIP。GitHub 已为 `v0.1.1` 生成两份归档，可从原构建运行 `47612259216` 补发。Android 候选已构建，签名步骤失败。公共产品 Release 仍待 Android、Linux 与原生签发资产齐备。 [Apple 归档流程](updates.md#macos-与-ios-当前发行) · [GitHub 客户端运行](https://github.com/verloren-droom/Ekdys/actions/runs/47612259216)

第一方插件由默认分支产品检查触发。工作流按清单版本发布独立标签、归档及校验清单，并从同一批已验证文件更新 `plugin-packages` 分支。本机通过实际 CLI 核对聊天客户端、聊天服务端和 AI Agent 的归档，并通过本地 Git 验证制品分支创建、快进和保留其他插件的文件。完整工作区检查通过，含 229 项 Python 测试及 159 份文档检查。日志位于 `.cache/ci-diagnosis-20261205/apple-plugin-release-workspace.log`。 [插件发行说明](../../plugins/README.md#开发插件)

### 统一版本发行与自动更新（2026-12-06）

main 的产品、客户端及文档检查均通过当前提交后，自动比较产品配置与远端正式标签。版本递增时创建 `v<版本>` 标签及发行草稿，并启动该源码版本的客户端构建、原生 Release 候选及正式签名流程。重跑时核对已创建标签、草稿和构建调度。各平台资产按实际身份、签名或收据及摘要进入同一草稿，全部齐备后自动构建 SDK 并发布。预览标签统一为 `v<版本>-preview.<序号>`，发布五个客户端制品、SDK、摘要及构建来源。客户端及包内 CLI 从匹配的应用包更新，独立 CLI／服务端核验原生签名版本、目标、flavor、序号及内容。 [发行和更新流程](updates.md) · [原生更新契约](../contracts/host/self-update.md)

本机 macOS ARM64 使用固定 Rust 1.99.1、OpenSSL 3 及四个 Rust 测试线程通过完整工作区检查，Rust 1,044 项、SDK 89 项、Python 221 项通过、文档 159 份。随后添加的发布恢复和同摘要续传回归通过，定向 Python 19 项及客户端更新与下载 18 项通过，实际 CLI 桥接版本回归和修改文件的 Dart 静态分析通过。前次完整计划在原 Rust 文档测试阶段期限耗尽，保留其日志；成功复验日志为 `.cache/ci-diagnosis-20261205/versioned-release-workspace-recheck.log`。GitHub 自动触发及真实正式签发发布尚待验证，仍需原生／Linux 独立签名、Android 正式签名及 macOS Developer ID 公证环境。

### 原生更新 CI 使用发行构建（2026-12-06）

提交 `08bfb5d` 的 Ubuntu 工作区测试及 TypeScript SDK 打包通过。随后原生更新旅程将 `target/debug` 交给发行打包器，在准备首个候选时被拒绝。工作流为该旅程离线构建 `target/release` 下的四个程序，沿原发行打包器核验逐文件 64 MiB、总计 128 MiB 及摘要。本机 macOS ARM64 用 Release 产物通过原生更新的 11 项场景。 [产品工作流](../../.github/workflows/ci.yml) · [更新契约](../contracts/host/self-update.md#权威与输入)

### GitHub Actions 三项回归（2026-12-06）

提交 `42e9b0c` 的 Ubuntu 工作区测试已通过 Worker 大帧拒绝用例，后续当前状态服务误拒绝 Linux 匿名管道。Linux 改为核验 FIFO 所在的内核 `pipefs`。在 x86_64/glibc 虚拟机定向验证了原超时、溢出及 EOF 用例，并验证已删除目录项的命名 FIFO 仍会被拒绝。macOS 客户端的图片导出测试改为等待界面报告写入完成，再比较完整文件字节。 [当前状态契约](../contracts/host/current-state.md#部署命令与密钥输入)

该提交的 macOS 原生存储验收前七阶段通过，第六阶段用时 191.292 秒，第八阶段耗尽整套 270 秒时限。CI 的准备及验收共用 `opt-level=1` 构建，按原八阶段、串行用例及总时限继续验证。 [产品工作流](../../.github/workflows/ci.yml)

### Linux Worker 匿名内存分配（2026-12-06）

提交 `6c09ca7` 的客户端五目标构建、macOS 产品检查与原生存储已通过。Ubuntu 的 `show-default` 回归已通过，后续 `worker_process` 的无效请求拒绝测试失败。Linux x86_64/glibc 虚拟机用同一测试程序对照验证，修复前的 Worker 读取截断的大帧时因匿名 `mmap` 被 seccomp 拒绝而收到 `SIGSYS`。`mmap` 规则限定私有、匿名且不可执行的映射，并接受描述符占位值 `-1` 的两种 ABI 表示。修复后的 `worker_process` 11 项测试串行通过，覆盖截断帧和超限帧的退出码及空响应，以及合法大帧执行。对照日志位于 `.cache/ci-diagnosis-20261205/worker-probe/linux-x64-worker-ci-verification.log`。GitHub Ubuntu 完整流程待复验。 [Worker 契约](../contracts/host/worker.md#linux计算进程的系统调用隔离)

macOS ARM64 使用 OpenSSL 3 和四个 Rust 测试线程通过完整工作区检查。日志位于 `.cache/ci-diagnosis-20261205/workspace-worker-ci-loopback.log`。

### GitHub Actions 后续修复（2026-12-06）

提交 `f7d75e8` 的 GitHub 原生存储八阶段通过，Android、Linux 和 Windows 客户端构建通过。macOS 和 iOS 客户端在获取 Flutter 前失败，日志显示公开 Git 仓库克隆要求输入凭据。Apple 客户端改用 Flutter 官方 macOS SDK 归档，核对 SHA-256 和原固定提交。Ubuntu 产品检查通过 Clippy 和 Rust 测试编译，随后 CLI 回归在读取拒绝结果时收到 Linux socket 重置。测试现在按完整帧和子进程退出结果判定，核对意外输入的拒绝诊断。 [客户端构建](updates.md#flutter-客户端构建与发布) · [产品工作流](../../.github/workflows/ci.yml)

### macOS 预览版升级引导（2026-12-06）

正式签名版在发现匹配的旧服务器配置和登录记录时，可引导使用原账号重新认证。确认 Data Protection Keychain 回读成功后才显示保存成功。用户可稍后从「设置 → 连接」继续，也可用公开 `server-login.json` 跨容器恢复连接。Flutter 测试验证引导、钥匙串回读失败和公开配置导出，macOS Runner 通过 ARM64 Swift 类型检查。真实 Developer ID 包的跨容器升级与重启恢复仍待签名环境验证。 [客户端契约](../contracts/host/client-ui.md#macos-预览版升级)

### 三项产品 CI 回归（2026-12-06）

本轮下载的三个 GitHub 制品显示，Linux 无引擎 Worker 通过，随后媒体沙盒的两个 ioctl 比较被 x64 GNU/Linux Clippy 拒绝。ioctl 编号现在按 Linux 的 32 位请求值转换后再参与过滤。macOS 工作区在编译 Rust 测试目标时触及原 180 秒期限。工作区先单独编译测试产物，再按 180 秒期限运行同一组测试。 [产品检查](../../.github/workflows/ci.yml) · [工作区流程](updates.md#工作流)

原生存储制品的第六阶段停在 WebSocket 字节限流回归的发送量断言。回归发送端已移除该用例的逐批休眠，缓冲读取及会话撤销用例仍按各自的原条件验证。收包回归以服务端字节限流计数区分拒绝原因，同时检查另一会话继续收发和原凭据重连。服务端每秒 256 KiB 字节预算和原生存储八阶段 270 秒验收期限继续适用。 [会话契约](../contracts/host/event-sessions.md)

本机固定 Rust 1.99.1 交叉检查 Linux x64，全工作区 Clippy 通过。macOS ARM64 通过完整工作区检查，本机使用 OpenSSL 3 和四个 Rust 测试线程，Rust 1,042 项、Python 212 项通过。收包、缓冲读取和会话撤销三项定向回归通过。

本机使用固定 SQLCipher 重跑原生存储八阶段时，第六阶段通过字节限流回归，另在共享背压旅程的初始化阶段出现一次 Worker 1 秒超时。该旅程独立复跑六次通过，相邻网络与存储测试 28 项通过、9 项按条件跳过。原生存储整套验收仍以实测结果为准，保留启动期限和故障证据。

### 平台构建与测试证书（2026-12-06）

提交 `7a1fdc6` 的 GitHub 制品确认 Android ARM64 开发包和 iOS 未签名包构建成功。macOS 客户端、工作区与原生存储日志中的 TLS 失败可用 LibreSSL 和带默认扩展的测试配置复现。合成证书改用仓库内请求配置、P-256 命名曲线编码和 SHA-256。CI 的 macOS 测试显式选用 OpenSSL 3，生成需要指定生效时间的合成 CRL。本机 CLI 库、服务端回环 TLS 和 SMTP 定向测试通过。Linux 客户端使用固定 Flutter SDK 附带的 Dart CLI 完成静态分析并保留进程清理检查。Windows 托盘代码移除触发 MSVC `C4456` 的变量遮蔽。

Linux Worker 在 GitHub 的跟踪复跑以启动保护错误退出。本机 x64 GNU/Linux 虚拟机继承一个额外合成描述符时可复现同样的失败，关闭额外描述符后同一用例通过。CI 在进入 Cargo 测试进程时移除继承的运行器描述符，并记录失败前的系统调用，Worker 本身继续拒绝非预期描述符。用 OpenSSL 3 复验时 58 项 CLI 库测试和 47 项对等连接测试通过。默认完整工作区检查在已有 1 秒 Worker 启动超时处失败，单独使用原期限复验对应服务端用例通过。GitHub 实际触发条件及三平台修复效果待新运行核实。[产品检查](../../.github/workflows/ci.yml) · [客户端构建](../../.github/workflows/client.yml)

macOS 测试交付使用 ARM64 Release 预览 ZIP。2026-12-06 本机重新构建的 ZIP 为 14,284,858 字节，核对 SHA-256、解压后的应用签名及应用、CLI、worker 的架构，并完成应用启动检查。同为 ad hoc 签名且使用相同沙箱权限的合成探针向 Data Protection Keychain 写入时收到 `errSecMissingEntitlement`，预览包依赖用户手动登录，全新插件库允许会话内授权。已有受保护的插件库在钥匙串不可用时继续锁定。证据位于 `.cache/macos-preview-20261206/`，其他设备的启动待验。macOS 正式公证工作流改为选定正式标签后手动运行。[macOS 构建](updates.md#macos-正式构建自动化)

### 跨平台持续集成与 Android 正式构建（2026-12-05）

初次提交 `c5307a7` 的用户下载制品显示：macOS 工作区 Clippy 先于 TypeScript 夹具生成，四个 Flutter 平台的 Pub 官方源与镜像锁文件不一致，macOS SQLCipher 下载响应使用分块传输，Android 准备阶段未找到 `sdkmanager`。已调整夹具生成顺序、将 Flutter 锁文件统一至 `pub.dev`、允许 SQLCipher 缺少 Content-Length 的响应并保留固定总长度与 SHA-256 验证、显式准备经摘要校验的 Android SDK 固定工具版本。正常 CI 输出同步保存准备及构建日志。[工作流](updates.md#工作流)

真实 SQLCipher 下载与本机静态构建通过。Flutter 官方源在线按原版本和摘要完成 `--enforce-lockfile`，静态分析通过。新增脚本回归通过。默认并发工作区复验中执行器边界测试超时，定向复验通过；四线程复验完成 1,039 项 Rust 测试、39 项忽略及 88 项 SDK 测试，在 Rust 文档测试阶段耗尽原 180 秒检查期限。独立 212 项 Python 回归和 159 份文档检查通过，整套默认计划待重新通过。

GitHub Ubuntu x64 的无引擎 Worker 测试返回 `worker_exited`。同一固定 Rust 版本的 GNU/Linux ARM64 和 x64 虚拟机测试均通过，未复现 GitHub 的错误，保留原失败记录及隔离门槛。新增测试报告及 CI 失败后的进程退出诊断，待 GitHub 新运行确认。日志位于 `.cache/ci-diagnosis-20261205/`。

Android 正式签名改用独立的托管构建和签名任务。签名环境维护公开证书指纹与别名，以及两个 GitHub 环境秘密。未签候选绑定源码提交、Flutter 版本及 APK 与原生运行时摘要；签名后保留原证书、包名、版本、签名方案、架构、对齐及原生内容核验。新的候选收据及拒绝回归在本机通过，托管签名结果待 GitHub Actions 真实运行。[配置说明](updates.md#android-正式构建自动化)

### 统一项目版本至 0.1.1（2026-12-05）

客户端、服务端、原生工具、TypeScript SDK 和第一方插件统一为 `0.1.1`。插件清单校验、依赖声明和发行记录同步使用新包版本。客户端开发构建号为 `0`，协议、API 和存储格式编号沿用 `1`。回归夹具的归档和绑定摘要已按新版本重建。[工程约定](engineering.md#兼容性分层) · [客户端与原生发行](updates.md)

Flutter 静态分析及 177 项客户端测试通过。工作区默认并发复验中，服务端启动测试复现历史 1 秒 worker 初始化超时，四个受影响用例分别通过定向复验；以四个 Rust 测试线程执行工作区检查，Rust、SDK 的 88 项测试及插件构建通过，更新最后两份合成包摘要后 210 项 Python 检查、四个 CLI 夹具和 159 份文档检查全部通过。原默认并发失败保留，初始化超时根因仍待查。日志写入 `.cache/`。

提交前清理自有源码和文档空白格式，复核 Git 文件清单和二进制资源。Xcode 个人 Team 及开发签名配置保存于被 Git 忽略的本机 `LocalSigning.xcconfig`，已核对原签名设置仍生效。仓库保留源码、合成测试资源与第三方许可，密钥库、生成物及本机数据留在本地。

### Android 正式签名构建入口（2026-12-05）

Android 直接分发使用 ARM64 Release 候选，Gradle 裁剪其他 ABI，签名机通过匿名输入向 `apksigner` 提供 PKCS#12 密码。最终校验覆盖证书、签名方案、包名和版本、Flutter 引擎、三个 Ekdys 原生运行程序、APK 对齐及所有原生库的 16 KiB 页对齐。`client-v*` 标签接入 GitHub Actions 正式签名工作流。本机先用一次性证书通过完整构建与验签，APK 为 13,775,772 字节。Flutter 图标字体从 1,645,184 字节裁到 22,180 字节。 [Android 签名](../../apps/ekdys-client/README.md#android-签名) · [Android 正式构建自动化](updates.md#android-正式构建自动化)

同日首次生成长期发行身份，完成 Android ARM64 Release 签名。最终 APK 的包名为 `com.benfach.ekdys.client`，版本为 `0.1.0`，Android 版本号为 `1`。APK 通过最终签名校验及 SHA-256 复核，证书指纹与独立导出的公钥证书一致。APK 和校验清单位于 `.cache/ekdys-android-release-20261205/`。GitHub Release 上传、Actions 签名机运行和真机安装待验证。

### macOS Developer ID 正式构建入口（2026-12-05）

正式客户端标签接入独立的 macOS arm64 GitHub Actions 签名工作流。签名脚本构建 Release 主程序、CLI 和 worker，核对证书与描述文件。Developer ID 流程启用 Hardened Runtime，提交 Apple 公证，装订票据后复核解压产物再输出 ZIP。签名机通过钥匙串使用签名与公证凭据。Apple Development 身份完成了本机 arm64 Release 构建、归档、解压验签及三个执行文件的架构校验。另通过身份类型、描述文件匹配和公证拒绝记录的三项定向测试。Developer ID、公证、Gatekeeper 分发和 GitHub 签名机的真实运行仍待具备发布凭据后验证。[签名归档](../../apps/ekdys-client/README.md#macos-签名归档) · [签名机构建](updates.md#macos-正式构建自动化)

macOS 在签名前移除 Swift 主程序的本地符号，并在打包前、解压后核查开发产物。arm64 Release 两次 Apple Development 构建的应用逻辑大小减少 624,400 字节，压缩归档减少 113,285 字节。50 个归档文件与符号链接的路径一致，29 份资源及隐私清单逐字节一致，Swift 主程序保留全部 95 个外部符号。裁剪后的原生回归通过插件生命周期、聊天导航、键盘快捷键、托盘和主题等流程。工作区完整检查通过，包内开发产物回归追加通过。证据位于 `.cache/macos-sign-lean-verification-20261205/` 和 `.cache/macos-sign-lean-native-20261205.log`。

### 设置开关交互与自启动状态（2026-12-05）

设置开关的标题、帮助图标和开关各自响应操作。开机自启动的系统说明放入帮助浮层，待批准、冲突、路径提示或读写失败使用提示图标。Flutter 客户端完整回归通过 177 项，收轻浮层描边和阴影后静态分析及 11 项定向回归通过。截图位于 `.cache/settings-switch-20261205/screenshots/`。[开机自启动契约](../contracts/host/client-ui.md#开机自启动)

工作区完整检查通过。用户提供的 Xcode Debug 包使用本机 ad-hoc 签名，应用标识正确，缺少 CLI 和 worker。新构建的 macOS arm64 Release 测试包内含两个运行程序，解压后通过严格签名验证。归档、校验摘要和日志位于 `.cache/settings-switch-20261205/`。真实注销重登的启动行为和 Apple Development 签名下的钥匙串恢复仍待验收。[客户端签名说明](../../apps/ekdys-client/README.md#签名与本机加密存储)

### 客户端与服务端包标识（2026-12-05）

Ekdys 在 macOS、iOS、Android 和 Linux 使用 `com.benfach.ekdys.client`，Windows 使用同一任务栏应用标识。已核对 macOS 归档和 Android APK 中的应用标识及显示名称、Android 启动 Activity 与原生账号桥接，iOS 通过 Xcode 构建设置核对。Linux 标识通过 GLib 格式校验，Windows Runner 通过交叉编译语法检查。服务端包元数据为 `com.benfach.ekdys.serevr`，构建回执报告该标识。 [客户端签名说明](../../apps/ekdys-client/README.md#签名与本机加密存储) · [服务端构建](updates.md#构建与发布文件)

### 设置帮助浮层与会话暂停（2026-12-05）

开机自启动及隐藏本机的帮助改为贴合问号的浮层。服务器文件限额、头像审核和昵称过滤复用说明入口。点击帮助与切换互相独立。聊天下载停在已确认分片时，当前会话可以发文字。继续下载先等待当前文字请求返回，再用最新视图修订请求下一片。定向测试通过实际 Flutter 界面和客户端桥接验证。macOS 本机验证 177 项 Flutter 测试。三项截图用例覆盖开机自启动及隐藏本机、附件进度与暂停、图片查看器。macOS arm64 归档及 Android arm64 APK 通过本地签名检查和归档校验。截图与构建证据位于 `.cache/settings-delivery-20261205/`。 [客户端设置契约](../contracts/host/client-ui.md#应用设置) · [附件交互](../contracts/host/widgets.md#附件交互)

### 聊天附件原件、缓存与会话进度（2026-12-05）

开机自启动、隐藏本机和 iOS 防窥模式的常驻说明移至帮助按钮，待批准等系统状态继续在原行显示。聊天的静态 PNG、JPEG 保留原件，发送确认提示字节超限。像素超出预览预算时仍可发原件。会话缩略图按比例限制在 320 × 184 逻辑像素内，查看器的减号、加号及适配按钮按实际变换比例更新。

传输中的附件在会话卡片上按已确认字节显示环形进度、大小和速度。暂停等待当前片回执，继续发送后续片，沿用当前操作期限。工作区缓存最多 16 件、合计 8 MiB。返回会话时命中的附件先重新核对首片和当前访问权限，再自动展开可预览内容。现有服务端保留聊天记录，客户端缓存跟随账号工作区寿命。 [控件契约](../contracts/host/widgets.md#附件交互) · [聊天附件协议](../../plugins/chat-ts/docs/protocol.md#图片视频与文件边界)

macOS 本地静态分析通过。Flutter 完整用例通过 175 项，独立补跑真实聊天客户端包的安装权限用例通过。测试覆盖 PNG／JPEG 原字节、超出像素预算的原文件、宽窄屏查看器缩放、缓存重新展开、上传和下载卡片暂停／继续。工作区实现和工具检查通过，签名指南链接修正后文档检查通过。 [签名与密钥保管说明](../../apps/ekdys-client/README.md#签名与本机加密存储)

### 手机 Wi-Fi 文件传输与聊天图片读取（2026-12-05）

Android NOH-AN01 与 Mac 使用同一局域网、同一份输入，在原生双向认证连接上交替测量原始模式与显式 LZ4 模式（各两次）。39,599,198 字节的合成结构化日志，原始模式分别 16.97、15.33 秒，压缩分别 3.69、8.44 秒。47,607,197 字节的 H.264 MP4，原始模式分别 17.97、18.52 秒，开启压缩分别 18.78、22.22 秒。各次双方均核对完整 SHA-256，接收端完成加密落盘与同步。视频保留默认原始模式；两次样本不足以估计长期吞吐。另测固定 512 KiB TCP 接收窗口无一致收益，交给系统自动调节。 [压缩和回退契约](../contracts/host/peer-connections.md#慢链路上的可选文件压缩)

同一部 Android 手机采用原始模式，通过 Wi-Fi 实际发送有效的 1,094,948,095 字节 H.264 MP4。在 128 MiB 处终止 Mac 接收进程后，用同一加密候选恢复，剩余 960,730,367 字节耗时 444.76 秒（约 2.06 MiB/s）。双方核对完整文件摘要，接收端确认加密候选已持久同步。该用例由原生控制器单独授权超过 1 GiB 的传输，普通图形账号仍有独立的附件路径。证据在 `.cache/image-transfer-20261205/wifi-mp4-resume.log`。

macOS 本机账号与聊天插件 release 链路上，直接处理匹配的已认证分片回执后，两张 151,054 字节的图片首次读取：普通账号从 9.18、9.26 秒降至 7.75、7.84 秒，管理员从 15.46、15.52 秒降至 14.06、13.69 秒。双向均逐字节核对，随后继续发送文本。以上图片数据来自图形客户端所用的原生账号桥；Wi-Fi 大文件数据来自独立文件通道。原始日志在 `.cache/image-transfer-20261205/`。 [控件附件交互](../contracts/host/widgets.md#附件交互)

### 原生数据流与加密文件断点续传（2026-12-05）

通用传输现在可在新认证连接上从接收方重新验证的前缀恢复。首次连接继续顺序发送。恢复时校验完整对象限额和前缀摘要，最终核对完整 SHA-256。CLI 接收进程重启可在原加密候选上继续写。macOS release 实测 1,025 MiB 加 19 字节的文件在 768 MiB 处断线，第二次上传 269,846,924 字节 TLS 流量，其中剩余正文 269,484,051 字节。接收端解密文件并验证完整摘要。另测源前缀变化、尾部写断、候选损坏、错误绑定和完整候选重连。工作区通用文件接口及数据流不依赖聊天业务。 [续传契约](../contracts/host/peer-connections.md#已校验前缀的断点续传)

原生调用方可每约 125 毫秒获得总量、检查通过的复用量和当前连接已传量，完成回执独立。修复可在空目标中重建损坏对象的健康前缀并从第一处损坏继续传输，原件保持可复核。已覆盖源文件变化、整条记录损坏、存储已满后归还并发名额，以及普通字节流在非对齐偏移处恢复。 [损坏恢复和进度](../contracts/host/peer-connections.md#损坏候选的恢复与实时进度)

Android ARM64 真机通过 Wi-Fi 向 Mac 原生接收端发送相同大小的合成文件，在 128 MiB 处终止接收进程。第一次测试的控制器等待时间不足。第二次按慢链路给出独立测试授权，在新接收进程从原候选恢复，后续 940,572,691 字节约用 370.12 秒，两个原生端点均收到完整摘要回执，Mac 确认加密文件持久同步。USB 只承载测试控制、临时配对材料和回执。该测试经过原生 CLI，不覆盖图形聊天附件。日志位于 `.cache/image-transfer-20261205/android-wifi-long.log`。

### 二进制大文件与聊天图片实测（2026-12-05）

在 macOS arm64 的 release 构建上，两组本机原生 CLI 同时传输各 1,025 MiB 的文件。接收端完成加密写入和同步分别用时 5.60、5.63 秒，从传输开始到读回并复核 SHA-256 分别用时 7.36、7.38 秒。磁盘读写器改用原位加解密，消除每个满块的一次复制及每路 256 KiB 加 16 字节的重复缓冲。独立 mTLS 通道丢弃输出的单文件 4 GiB 加 19 字节测试用时 4.20 秒。两路并发传输时，32 次独立控制请求的本机中位数为 0.096 毫秒，最大值为 0.544 毫秒。手机 Wi-Fi 吞吐另行验证。 [二进制文件通道](../contracts/host/peer-connections.md#已选文件的独立二进制传输)

图片发送原先每写入一小片就经过一次账号和插件往返，累计请求还可能在第二张图触发管理员监督进程退出。管理员操作与待认证接入现在分别计量。已协商支持的工作区一次提交最多 9,216 字节并核对已写入的回执，客户端按已确认字节显示进度。151,054 字节的 PNG 每张需要 17 次数据回执。使用相同本机 release 环境，管理员连续发送两张分别耗时 2.20、2.06 秒，普通账号分别耗时 1.07、1.10 秒。两个方向均逐字节核对两张图片并继续收发文本。接收者初次下载仍按小片读取，各次为 9.18 至 15.52 秒。当前窗口附件通道仍限定 512 KiB。证据位于 `.cache/image-transfer-20261205/`。

### 服务器文件传输设置与二进制通道（2026-12-05）

服务器管理员可按修订读取、修改或关闭单文件限额，初始值为 1 GiB。macOS 回环完成两路并发各 1,025 MiB，以及单路 4 GiB + 19 字节的原生 mTLS 验证。长度不一致或传输中调低限额均拒绝候选；后续合规传输可用。原生 CLI 的加密落盘测试分别对两份超过 1 GiB 的文件读回校验。账号测试在同一连接拒绝超过 32 字节的上传和历史文件分片，放宽后读回已上传的 512 KiB MP4 并校验 SHA-256（上传 60.02 秒，下载 45.26 秒）。图形聊天仍走 512 KiB 分片通道，普通账号大对象上传、接收方按会话授权读取和移动端文件句柄接入仍待交付。 [账号策略](../contracts/host/accounts.md#服务器文件传输策略) · [配对传输](../contracts/host/peer-connections.md#已选文件的独立二进制传输)

### 附件传输与界面操作反馈（2026-12-05）

普通账号工作区从当前控件视图识别附件动作。两端协商后使用独立分片额度，分片调用以一帧请求及一帧回执传输。业务格式及持久化规则由聊天插件提供。单件默认上限从 128 KiB 提升至 512 KiB。文本文件保留格式校验，发送确认只显示名称和大小。附件大小按 B、KiB 或 MiB 显示。输入框与附件操作菜单共用较宽的样式。 [控件契约](../contracts/host/widgets.md#附件交互) · [聊天附件协议](../../plugins/chat-ts/docs/protocol.md#图片视频与文件边界)

macOS 本机 TLS 回环用真实 CLI、worker 和加密存储完成 512 KiB 合成 MP4 上传及接收方读取，分别用时 61.3 秒和 45.2 秒。核对完整字节与 SHA-256，附件读取被拒后在原工作区发送普通消息。1 MiB 调试构建试验触及原 120 秒上传窗口。记录范围为单件回环传输，原生安装包与 Android 真机待验。

设置页选择或拖入服务器配置在保存后显示成功提示，配置清除在对应对话框内显示结果。主题导入、插件安装和附件复制增加成功反馈。Flutter 静态分析、完整 174 项测试、SDK 88 项测试和相关 Rust 严格 Clippy 检查通过。 [客户端桥接](../contracts/host/client-ui.md)

### 聊天图片查看器（2026-12-05）

会话附件和发送确认共用全窗图片查看器。左右控件按当前消息窗口或待发送列表切换图片，底部控件缩放或恢复适配。右上角提供图片信息、另存为和关闭，默认隐藏文件信息。会话内已取得的预览直接呈现内容，未读取的附件显示类型缩略图、名称和大小。 [聊天附件协议](../../plugins/chat-ts/docs/protocol.md#图片视频与文件边界)

Flutter 静态分析、全套 173 项和附件专项 6 项通过。另存为测试模拟系统选择器并核对实际写出的字节。宽窄屏截图与日志位于 `.cache/chat-image-viewer/`。

### 聊天附件预览与消息操作（2026-12-05）

会话内与发送确认的文本预览使用等宽代码块。会话内的文件信息与收起箭头并排放在预览下方。独立预览用同一行显示文件名和关闭按钮。附件菜单与输入框的加号菜单共用样式，可引用整条消息、复制原件和另存为，发送者可在服务端规定的时限内撤回。macOS 和 Android 使用系统剪贴板保存复制的附件，粘贴进入当前会话的发送确认。 [聊天说明](../../plugins/chat-ts/README.md#主要操作) · [附件契约](../contracts/host/widgets.md#附件交互)

Flutter 全套 173 项及 SDK 88 项通过，聊天两端处理器检查和 Rust 附件引用专项通过。macOS Swift 类型检查和 Android ARM64 Kotlin 编译通过。剪贴板往返由 Flutter 模拟原生通道验证，实际系统剪贴板交互待验。全仓检查在 CLI 插件更新授权用例返回 `gui_operation_invalid` 后中断。日志和截图位于 `.cache/chat-preview-refinement/`。

### 插件启动反馈与附件查看（2026-12-05）

客户端插件启用使用原 CLI 进度通道显示包校验及启动阶段。服务器插件管理用同一种卡片进度呈现权限复核和启停回执。Flutter 静态分析及 172 项回归通过，覆盖更改已安装脚本或资源后拒绝启动。默认与 SQLCipher 服务端的签名选包专项通过。默认构建的模拟 worker 首轮在获准启动分支触发期限错误，隔离复验通过。 [客户端桥接](../contracts/host/client-ui.md) · [插件准入](../contracts/host/package-admission.md)

附件默认只显示文件信息，用户点击后按原读取权限展开，缓存保留在有界内存。另存为经系统选择器交付原始接收字节。图片发送保留合规尺寸内的原字节，超限时使用原编码格式重新编码。聊天插件两端处理器检查与真实 TLS 回环通过。macOS arm64 ZIP 与 Android arm64 APK 已生成，归档检查通过。Android 另存为未进行真机交互验收。截图和本地验证日志位于 `.cache/chat-attachment-verification/`。 [附件契约](../contracts/host/widgets.md#附件交互) · [聊天附件协议](../../plugins/chat-ts/docs/protocol.md#图片视频与文件边界)

### 设置开关样式（2026-12-05）

防窥模式、隐藏本机和开机自启动共用设置行与主题开关。Flutter 静态分析通过。完整客户端测试有 167 项通过，大归档用例在 worker 期限内未返回，原条件下单独复验通过。macOS arm64 测试 ZIP 与 Android arm64 APK 已重建，签名和归档完整性检查通过。

### 业务插件目录与专项验证（2026-12-04）

聊天的开放接口示例、实际包回归及本机验收工具随插件维护。共享工作区检查和发布流程从同一清单构建第一方包。Rust 和 Flutter 的专项接线仅用于测试，公共接口和平台适配仍由对应模块维护。 [插件目录](../../plugins/README.md) · [本机聊天测试](../../plugins/chat-ts/test/integration/README.md)

完整工作区 15 步通过，Rust 1029 项通过、35 项按条件忽略，SDK 88 项和 Python 207 项通过。Flutter 静态分析及 168 项客户端测试通过。启用 SQLCipher 后，真实账号、存储、插件开放接口及管理专项共 20 项通过。双身份 TLS 回环完成发送、搜索、撤回和重启恢复。三个第一方包重建后逐文件摘要一致，归档与 CLI 计算的包摘要一致。

macOS 本机原生测试完成插件授权、导航、独立窗口、主题和退出后的 CLI 回收。首次完整运行经过聊天步骤后，旧主题测试包因使用原字段而被拒绝，修正为当前字段后复验通过。工作区与原生核对记录分别为 `.cache/plugin-boundary-workspace-final.log` 和 `.cache/client-checks/native-result.json`。

手工预验收的计划停服专项已确认管理员可以创建和替换计划，普通账号能登录。领取待确认公告时未收到公告，未执行后续停服验证。复查公告投递前继续保留该验收缺口。记录见 `.cache/plugin-boundary-final-checks.log` 和 `.cache/plugin-boundary-native-account.log`。

### 音视频附件与 SDK 多语言（2026-12-04）

SDK 提供语言表校验、按语言选取与回退、占位符替换和备用语言渲染。聊天与 AI Agent 从各自的语言表生成导航和界面翻译。SDK 同时提供附件分片长度、Base64 和分段记录校验，Rust 宿主维护加密存储与修订复核。聊天按服务器配置检查会话成员、格式、单件和批次上限，完整暂存后以一次会话记录事务提交消息。 [SDK 指南](../../sdk/ts/GUIDE.md#多语言) · [附件协议](../../plugins/chat-ts/docs/protocol.md#图片视频与文件边界)

单件上限为 128 KiB。macOS 与 Android 播放自包含的 AAC/M4A 和 H.264/MP4。预览显示常驻的播放／暂停、进度条和时间。macOS 的 AVFoundation 本机探针实际加载、播放并释放两份合成媒体，macOS Release 及 Android arm64 Release Kotlin 编译通过。Flutter 静态分析及 168 项客户端测试通过，专项覆盖宽窄界面、播放指令、暂停、拖动进度和关闭释放。Flutter 截图包含播放控件，原生视频帧单独验证。Android 真机播放及更大媒体仍待验收。最终界面截图和平台日志位于 `.cache/chat-media-controls-20261204/`。

完整工作区 15 步通过，Rust 1029 项通过、35 项按条件忽略，SDK 88 项和 Python 207 项通过。首次完整检查因磁盘空间不足中断，清理可重建的 Cargo 产物后通过。SQLCipher 账号专项在补齐新增附件后的下一槽断言后 7 项通过，覆盖真实 CLI、worker、双账号 TLS 上的分段发送和接收方读取。工作区日志位于 `.cache/chat-media-20261204/workspace-retry.log`，账号日志位于 `.cache/chat-media-final-20261204/account.log`。

早期图片、批量附件和窄屏输入栏的验收记录见[聊天附件与输入栏迭代](history/clients.md#聊天附件与输入栏迭代2026-12-04)。

### 检查工具归属与客户端制品（2026-12-04）

账号、SQLCipher 和存储故障检查共用工具层的有限子进程所有者。对等连接的 Node 测试移入 CLI 测试目录。macOS 客户端 CI 给真实 CLI 聊天回归传入同次构建的包。预览暂存核对构建收据及最终交付副本，只计算一次附件摘要，拒绝重复收据字段。 [仓库工具](../../scripts/README.md) · [构建与发布](updates.md#flutter-客户端构建与发布)

完整工作区 15 步通过，Rust 1029 项通过、35 项按条件忽略，SDK 87 项和 Python 207 项通过。客户端检查包含 CLI 图形桥接 16 项、服务器 19 项和 Flutter 160 项，静态分析通过。无默认特性的 worker 通过 3 项测试、6 项按条件忽略，覆盖同步及交互请求拒绝不可用后端。普通账号和邮件的 SQLCipher 持久窗口专项各通过 1 项。

原生 SQLCipher 的编译准备八阶段通过。完整验收前七阶段通过，第二阶段核对四次 Store 强制终止和恢复，第八阶段在剩余 31.6 秒时耗尽 270 秒总预算。独立诊断中，第八阶段在 64.1 秒内通过，83 项通过、40 项按条件忽略，密钥交接和写入失败恢复也通过。整套限时资格仍待取得。日志位于 `.cache/repo-organize-followup-20261204/`。

### 仓库职责与验证入口整理（2026-12-04）

Flutter 将桥接字段校验归入通用 JSON 模块。插件标识、权限、存储用量和更新回执由包元数据模块处理，本地安装、远端账号和插件视图各自管理所属操作。完整工作区检查加入聊天与 AI Agent 包的构建及随包测试，CI 复用同一入口。旧插件适配器及其构建实测迁入历史，当前架构和开发入口按现有职责修订。 [客户端桥接](../contracts/host/client-ui.md) · [工作区检查](../../scripts/README.md#检查) · [装配历史](history/clients.md#插件工作区与装配迭代2026-12-03-至-2026-12-04)

macOS 本机完整工作区 15 步通过，Rust 1029 项通过、35 项按条件忽略，SDK 87 项和 Python 206 项通过。Flutter 静态分析及 160 项测试通过。三份插件包的 9 个构建文件逐字节一致，各归档均通过同源码 CLI 安装及摘要复核。SDK 归档通过离线安装、类型检查和调用。159 份 Markdown 通过检查。无默认特性的 worker 依赖树未包含 QuickJS，本轮未运行该配置的 worker 测试。日志位于 `.cache/repo-organize-20261204/`。

### 聊天启用权限与应用设置（2026-12-04）

聊天客户端包将「使用已登录的账号」声明为启用必选项，通知可选。CLI 在本地和账号工作区挂载前校验全部必选权限。首次 Flutter 回归发现缺少必选项的拒绝回执导致本地运行时退出，现已将该回执的清理范围收窄到本次授权候选。该拒绝保留已安装的导航入口，用户可进入未启用页并定位管理条目。账号权限经确认后，未登录的用户可从聊天工作区进入登录。应用设置按外观、通用、隐私、连接、关于分组，宽屏使用双列，窄屏或字号放大时采用单列。 [账号会话契约](../contracts/host/accounts.md#同一账号连接中的插件会话) · [应用设置契约](../contracts/host/client-ui.md#应用设置) · [聊天安装说明](../../plugins/chat-ts/README.md#安装与使用)

工作区 13 步通过，Rust 1029 项通过、35 项按条件忽略，TypeScript SDK 87 项和 Python 206 项通过。启用 SQLCipher 后，真实 CLI、worker 和普通账号 TLS 回环的 4 项聊天专项通过，验证仅授予通知被拒，授予账号访问后可读取会话及消息。Flutter 静态分析及 160 项测试通过，覆盖同一 CLI 进程中重新授权、窄屏和两倍字号下的设置操作。导航入口专项在 1100 和 325 逻辑像素验证拒绝后仍可进入未启用页。macOS 双窗专项和完整原生旅程通过，覆盖取消后保留窗口、原窗口重新授权、托盘入口随工作区重新挂载失效和从聊天定位服务器设置。完整旅程修正了托盘和窄屏返回的断言顺序，测试时限为 120 秒，本轮耗时约 71 秒。客户端和服务端聊天归档均通过同源码 CLI 安装和摘要校验。截图和本地验证日志位于 `.cache/chat-required-20261204/`。

### 未启用工作区的启用入口（2026-12-04）

未启用工作区显示插件标志、名称、状态及「去启用」。按钮在主窗口打开插件管理，按原 ID 和摘要定位条目，保留原列表顺序。高亮持续 4 秒，结束后保留滚动位置。启用及权限确认由原开关流程处理。 [客户端契约](../contracts/host/client-ui.md#管理页工作区与外壳贡献)

Flutter 格式、静态分析及 160 项测试通过。专项覆盖 1100 和 360 像素窗口、40 个前置条目、目标切换、定时清除以及按钮点击时未启动插件。macOS 原生双窗旅程通过，验证由独立窗口定位主窗口开关，再由用户启用，内容回到原独立窗口。真实移动端待验。日志与截图位于 `.cache/disabled-workspace-20261204/`。

### AI 助手的模型搜索、草稿与图标（2026-12-04）

模型目录可按名称在本机搜索。选择结果复用原模型索引及受信 HTTPS 目标。返回目录恢复搜索前的页码。工作区在查看历史及打开本地表单时保留同一输入和接收方的文件选段。HTTPS 撰写回执提示错误时保留提问和选段。Logo 使用含「AI」字样的机器人头像，SVG 可独立操作天线、机身和字样，插件包包含 128×128 静态 PNG。 [AI 助手说明](../../plugins/ai-agent/README.md)

TypeScript SDK 87 项和 Flutter 159 项测试通过。五种合成提供方工作区检查覆盖搜索、分页和接收方绑定。macOS 上使用真实 CLI、worker 和合成回执验证安装、图标读取与解码，以及宽屏和 320 像素窄屏搜索，客户端专项覆盖草稿、迟到回执与撤权。macOS arm64 ZIP 解开后通过签名和摘要检查，同源码 Release CLI 验证新版插件归档及图标字节。归档应用的实际图形启动、真实模型账号和移动端待验。证据位于 `.cache/ai-agent-search-20261204/`。

### 同账号设备连接确认（2026-12-04）

「我的设备」支持向同账号的可见在线设备发起邀请。接收方确认或拒绝，双方可取消或结束。服务端使用现有账号 TLS 通道及在线目录，在内存中绑定两端登录会话，邀请发出后 120 秒失效。确认状态由原设备目录回执携带，复用 40 秒刷新周期。CLI 复核账号与协议选择，AI 插件的模型凭据和业务正文留在所属工作区。设备配对、加密直连的图形入口及手机访问电脑工作区仍待接入。 [账号契约](../contracts/host/accounts.md#同账号设备连接确认) · [AI 插件开发说明](../../plugins/ai-agent/docs/harness.md#设备发现与远程开发)

本机双登录 IPv4 TLS 回环验证邀请、接收端确认、发起端越权拒绝、隐藏后清除和旧 ID 拒绝。Flutter 设备页专项 4 项通过，覆盖宽窄界面、40 秒单请求刷新和丢弃迟到回执。最终 Flutter 静态分析及 158 项测试通过。工作区 13 步通过，Rust 1029 项通过、35 项按条件忽略，Node 87 项和 Python 206 项通过。首次界面回归中，迟到回执用例仍按独立状态请求断言。状态并入目录后，专项改为验证目录回执并通过。Android 与 macOS 真机的跨设备验证待做。证据位于 `.cache/ai-agent-history-20261204/`。

### 最近提问列表（2026-12-04）

AI 助手的「最近提问」按最近优先显示当前工作区的 5 条成功问答。列表显示问题摘要，详情显示问答正文及原模型，页首加号进入新提问。问答、模型配置和 API Key 的生命周期随当前工作区实例。 [提问与回看](../../plugins/ai-agent/README.md#提问与回看) · [控件契约](../contracts/host/widgets.md)

macOS Flutter 专项使用真实 CLI、worker 和合成回执，覆盖 780 和 320 像素宽度的列表、详情中的原模型、从列表发起提问以及同源目录路径变更时拒绝交付密钥。日志与截图位于 `.cache/ai-agent-history-20261204/`。

完整工作区 13 步通过，Rust 1028 项通过、35 项按条件忽略，Node 87 项和 Python 206 项通过。真实提供方账号和移动端待验。

macOS arm64 本地测试 ZIP 解包后通过严格签名和构建文件摘要检查。独立 Release CLI 通过新版插件归档安装与摘要复核。应用内 CLI 使用 App Sandbox 继承签名，直接在终端运行被系统终止。归档应用的实际图形启动及应用内安装待验。

### 模型目录原授权刷新（2026-12-04）

已连接的 AI 助手工作区可从模型菜单刷新目录。通用 HTTPS 读取模式只接受当前配置确认过的精确 GET 地址，复核包、作用域、HTTPS 源、后续请求路径和认证方式。有效结果才替换列表，当前模型与选段接收方保持原绑定。完整目录缺少当前模型时由插件提示。 [受信请求契约](../contracts/host/widgets.md#受信-https-请求) · [插件使用](../../plugins/ai-agent/README.md#选择连接方式)

macOS Flutter 专项使用真实 CLI、worker 和合成回执，验证同源路径变化时拒绝交付密钥、刷新原路径时复用当前凭据、新模型出现后可直接选择。用量与输入草稿在刷新前后可用。日志与截图位于 `.cache/ai-agent-refresh-20261204/`。

### 标准客户端 HTTPS 请求与插件独立打包（2026-12-04）

新增前台 `client.https.request` 授权。控件可提交有界的 HTTPS 请求描述，CLI 单次进程校验目标、TLS 和 HTTP 帧，并交付限定字段。客户端持有当前工作区的凭据与取消句柄。插件保有提供方格式、模型列表和用量解析，AI 插件的专用 Rust crate 和客户端专用打包入口已移除。首次迁移需要更新标准客户端和确认新权限。 [请求契约](../contracts/host/widgets.md#受信-https-请求) · [AI 插件构建](../../plugins/ai-agent/README.md#安装和构建)

macOS 本机完整工作区 13 步通过，Rust 1027 项通过、35 项按条件忽略，Node 87 项和 Python 206 项通过。新增 CLI 专项覆盖输入单次替换、受控地址、响应投影及 TLS 回环 GET／POST。AI 插件专项以标准 CLI 和 worker 验证授权、无效目录拒绝、候选凭据清除、原模型继续使用、过期选段拒绝及进程回收。提供方成功响应使用合成回执。初次专项暴露本机控件将业务拒绝误判成无效快照，统一拒绝处理后通过。外部模型账号和移动端仍待验。日志与截图位于 `.cache/ai-agent-request-20261204/`。

Flutter 静态分析及 157 项客户端测试通过。标准 macOS arm64 ZIP 解包后通过严格签名检查，归档中已移除专用适配器。独立 Release CLI 通过插件安装与摘要复核，并通过匿名管道握手及非公网地址拒绝验证。归档应用的实际图形启动待验。

### 插件制品与图标源文件整理（2026-12-03）

聊天客户端、服务端和 AI 助手共用单文件脚本打包入口。清单及处理器检查通过后才写入构建目录。归档和发布预检按资源表是否为空选择 `resources.bin`，空资源表保留清单原始字节。图标预览直接引用应用目录中的 SVG 源文件，移除三份相同的预览副本。 [插件归档](../plugins/system.md#构建插件包归档) · [项目标志](../../assets/logos/README.md)

macOS 本机完整工作区检查 13 步通过，Rust 1028 项通过、35 项按条件忽略，Node 87 项、Python 205 项通过，159 份 Markdown 通过检查。三个正式插件包与改动前的构建字节一致，均通过归档、CLI 安装与复核。注入处理器验证失败时，两个构建入口均保留原输出，空目录中也无新产物。发布流程验证覆盖本地文件选择和归档校验。完整日志位于 `.cache/organize-20261203.R6d0OJ/workspace.log`。

### 插件清单与控件命名（2026-12-03）

插件清单使用 `contributions[].type`，声明式页面使用 `view.page.type`。SDK 和 Rust 以 `WidgetInput`、`WidgetTextInput`、`WidgetAction` 和 `WidgetSnapshot` 区分处理器输入、输入框、动作声明及快照。CLI 持有 `WidgetActionTicket`，图形桥接按 `widgetId` 寻址。macOS 本机完整工作区检查和 157 项 Flutter 测试通过。新版 CLI 读取聊天客户端、服务端及 AI 助手包；SQLCipher 回环测试覆盖已登录账号的聊天调用与控件授权，AI 助手实装测试覆盖宽窄布局及回复。 [清单字段](../contracts/host/plugin-host.md#manifest-版本-1) · [控件交互](../contracts/host/widgets.md) · [图形桥接](../contracts/host/client-ui.md)

### 插件导航与独立窗口（2026-12-03）

导航栏和管理页的工作区入口可直接打开。停用时由客户端显示「插件未启用」，启用后才展示插件视图。macOS 原生测试同时打开两个插件窗口，验证停用提示、显式启用、窗口内操作、单独停用和逐个归还入口，两个窗口共用原 CLI 进程。Flutter 回归覆盖宽窄屏入口。真实账号回环测试验证：不授予账号访问时只显示离线工作区，明确授予后可以读取和发送消息，在分离窗口重新审阅时能看到原有选择。 [客户端契约](../contracts/host/client-ui.md#管理页工作区与外壳贡献) · [SDK 清单声明](../../sdk/ts/GUIDE.md#声明式控件)

### 同账号在线设备与隐藏本机（2026-12-03）

已接入普通账号长连接、管理员参与者通道及 Flutter「我的设备」。同一账号的两个真实 TLS 会话验证发现、隐藏与单端退出。自动化覆盖隐藏设置持久化、读取失败时暂停发布、切换会话后的迟到响应，以及 800 像素双栏、360 像素单栏及两倍字号。macOS 上使用合成设备数据生成界面截图，Android 真机互联待验。[设备目录契约](../contracts/host/accounts.md#同账号在线设备) · [远程开发接入范围](../../plugins/ai-agent/docs/harness.md#设备发现与远程开发)

### 单页工作区与本地文档审阅（2026-12-03）

Flutter 原生页支持独立表单、固定输入区、可选择的段落与围栏代码。macOS 可由用户打开单文件差异，通过系统文件选择器逐段应用、跳过和撤回。文件修订由原生端复核。平台范围与使用方式见[控件契约](../contracts/host/widgets.md#单页工作区)和[插件说明](../../plugins/ai-agent/README.md#审阅片段修改)。

### 工作区、插件传输与文档整理（2026-12-03）

Flutter 插件工作区按消息呈现、分页列表和输入编辑拆分。CLI 与服务端相关入口复用核心十六进制编解码；TypeScript SDK 的分块读写共用截止时间和取消处理。聊天插件在包内统一按 UTF-8 字节截取摘要与引用，默认引用已覆盖表情恰好放得下和跨过字节上限两种情况。[客户端目录](../../apps/ekdys-client/README.md) · [SDK](../../sdk/ts/README.md)

契约索引覆盖全部 21 份宿主契约。现行文档已核对安装校验、管理员角标及账号长连接，媒体业务规划归于插件文档。macOS 上工作区 13 步通过，Rust 1016 项通过、35 项按条件忽略，Node 87 项、Python 205 项通过。Flutter 静态分析及 149 项客户端测试通过，聊天两端正式包构建与附带检查通过。158 份 Markdown 通过本地链接及锚点检查。本轮验证范围为本机回归，日志位于 `.cache/repo-tidy-20261203/`。

### 头像待审通知、配置替换与敏感输入（2026-12-03）

管理员登录或回到前台时读取头像待审队列。系统通知独立投递，管理入口共享待审数量。导入服务器配置支持在已登录时确认替换。原生账号表单与发信邮箱表单支持按字段查看输入。 [账号资料](../contracts/host/accounts.md) · [客户端界面](../contracts/host/client-ui.md)

Flutter 静态检查及 149 项客户端测试通过。原生 macOS 表单已验证显隐切换、内容保留和窗口失焦遮蔽；Flutter 截图使用正式控件与合成申请。工作区回归首次与客户端测试同时运行时，一项隔离 worker 的 TLS 回执超时；独立重跑完整计划通过。Android 真机和系统通知横幅的实际送达仍待设备验证。证据位于 `.cache/admin-review-ui/`。

### 插件资源归属、主题与更新边界（2026-12-03）

本地和远程插件管理从选定包取得可选图标，客户端按包摘要复用。状态图标及辅助说明由插件声明，SDK、CLI 和 Flutter 验证同一格式。通用客户端的打包检查覆盖插件文件及残留的 Flutter 资源目录。 [包资源](../contracts/host/package-sources.md) · [控件契约](../contracts/host/widgets.md)

主题支持命名值、控件样式组合和页面进场动画，导入时校验引用和范围。核心更新与插件下载共用公网 IPv4 检查，更新元数据拒绝压缩正文。 [主题格式](../../apps/ekdys-client/themes/README.md) · [更新契约](../contracts/host/self-update.md)

macOS 工作区回归和 Flutter 148 项测试通过。两端聊天包图标与清单摘要、插件源图一致。macOS arm64 ZIP 与 Android arm64 APK 已通过签名校验，逐成员检查通过，旧插件目录、聊天包 ID、原图及两端脚本均未发现。隔离 TLS 验收首次与发布构建并行运行时，管理员夹具启动超时；独立重试通过管理员与普通账号登录、角色隔离、注册审批、聊天收发和定时停止。Android 真机登录待验。证据位于 `.cache/theme-motion-acceptance/`。

### 单实例、进程诊断与资料审核（2026-12-03）

macOS 实测重复启动客户端时原进程继续运行，第二次启动正常退出。管理监督器启动、停止业务子进程时，系统进程接口能读到角色名称及恢复后的原名。macOS 应用沙箱中的 CLI 名称实测不变；按需的进程列表通过 PID 区分同名实例。Android arm64 包已构建，Windows、Linux 桌面的重复启动仍待真机验证。 [服务端进程](local-servers.md) · [诊断命令](../../scripts/README.md)

头像申请使用管理员专属只读回执；客户端测试覆盖新申请提示、相同申请去重和待审数量相同但申请已更替。词表导入与聊天静音图标已有回归，审核截图来自正式 Flutter 组件和合成回执。交互验收脚本按系统用户互斥，手动诊断服务改为按需启动。测试服务的保护期限轮换仍会中断旧连接。 [资料契约](../contracts/host/accounts.md) · [验收说明](../../plugins/chat-ts/test/integration/README.md)

### 本人资料审核（2026-12-02）

普通账号资料页显示服务端审核结果。头像申请可按提交标识撤销；昵称命中词表保留原值。两项分别校验冷却期。管理员可独立设置策略，分批预览和处理头像。 [账号资料契约](../contracts/host/accounts.md)

### 全仓整理与本机回归（2026-12-02）

CLI 和 Server 共用错误诊断与公网 IPv4 判定，管理员操作复用部署和目标目录检查。客户端统一插件摘要格式校验，聊天插件合并六处视图翻译构建。工作区复用同批 SDK 和夹具产物；存储验收核对相同的 607 个源码路径，减少 65 次重复摘要读取。 [工作区检查](../../scripts/checks/workspace.py) · [本机聊天回归](../../plugins/chat-ts/test/integration/README.md)

macOS 工作区 13 步通过，Rust 1011 项、Node 87 项、Python 199 项通过，Rust 35 项按条件忽略。Flutter 静态分析及 140 项测试通过。真实账号聊天 4 项、回环 TLS 聊天 11 个场景通过；修正了 CLI 回归把默认昵称误当自定义昵称、缺少好友与搜索回执昵称字段的断言。管理员媒体权限与原生更新专项通过。156 份 Markdown 的本地链接通过检查，README 关系图已在本机渲染。日志位于 `.cache/deep-cleanup-txchavph/`。

原生存储首次在第七阶段耗尽整套 270 秒预算。按 CI 步骤准备产物后再跑，第六阶段一次 worker 调用在 exchange 等待响应满 1 秒。该用例随后按原期限单独通过；第七、第八阶段、密钥交接和写入失败恢复分别通过。整套限时验收仍待通过。

### 仓库目录、历史资料与测试入口（2026-12-02）

历史记录按主题拆为七册，逐段核对了原有 169 个章节、命令、测量和失败记录。客户端框架选型与三份原型报告集中到同一目录。移除三张旧界面截图，SDK 和 TypeScript 夹具的生成物忽略规则归入仓库根目录。 [历史索引](history/README.md) · [界面框架评估](../clients/evaluations/README.md)

六个账号终端驱动迁至跨应用测试目录，Rust 测试按 Python 模块启动。工具测试支持按模块单独执行，使用自定义 Cargo 目标目录时从对应目录读取程序。文档检查覆盖所有第一方源码目录及仓库维护的第三方补丁说明。 [测试资料](../../tests/README.md) · [工具入口](../../scripts/README.md)

macOS 完整工作区 13 步通过，Rust 1011 项通过、35 项按条件忽略，Node 87 项、Python 199 项通过，155 份 Markdown 通过本地检查。SDK 五文件归档通过离线安装、类型检查和运行。真实伪终端专项通过 18 个账号场景，启用 media 和 SQLCipher 的媒体权限专项通过授予、撤销、历史归档与恢复。首轮有三项启动测试超过原有 1 秒 worker 期限，随后保持原并发与期限复验通过，偶发超时的根因仍待确认。另一次复验发现服务生命周期测试缺少 HTTP 客户端导入，已修复并通过完整计划。日志位于 `.cache/repo-cleanup-20261202/`。

### 插件打包、回归边界与文档整理（2026-12-02）

通用构建命令生成插件包及归档并输出安装摘要，聊天两端使用同一入口。CLI 打包测试使用通用来源和路径。SDK 的清单与权限测试使用独立合成数据，两项聊天处理器回归移至夹具目录，由同一测试命令运行。文档导航指向职责所属页面，早期聊天接口证据移入历史记录。文档检查修正代码围栏收尾规则。 [打包说明](../plugins/system.md#构建插件包归档) · [SDK 验证](../../sdk/ts/GUIDE.md#在仓库中构建与测试)

macOS 上使用 Rust 1.99.1 与 Node 24.22.2 完整通过工作区 13 个步骤。Rust 通过 1011 项、忽略 35 项，Node 通过 87 项，Python 通过 198 项，另检查 148 份 Markdown。首次沙箱运行受回环监听权限限制，沙箱外复验发现 CLI 帮助测试仍依赖旧业务路径，迁移后完整通过。聊天两端归档各重复构建一次，归档字节和摘要一致，CLI 安装及复核通过。SDK 五文件 npm 归档通过离线安装、类型检查和运行。日志位于 `.cache/organize-workspace.hSGgCe/workspace.log`。

### SDK 与业务插件的描述和依赖（2026-12-02）

SDK 指南、npm 包说明及公开类型注释只说明通用接口。业务接入、部署和界面说明由插件文档维护。事件输入绑定统一说明为 `"view"` 和 `"declaration"`。SDK 的只读 API 测试与 CLI 的更新测试使用合成清单，聊天接口断言由聊天包测试和真实账号集成测试承担。共享呈现层的发送者标识使用通用文案。 [SDK 指南](../../sdk/ts/GUIDE.md) · [插件设计规范](../plugins/system.md)

Node 24.22.2 下 SDK 87 项通过。临时目录仅放 SDK 源码、构建配置和已有工具依赖，独立生成的 JS 与类型声明逐字节匹配仓库构建。运行时 JS 的 SHA-256 与改动前相同。npm 五文件归档通过离线安装、类型检查和运行验证，两段更新的指南示例通过类型检查及执行。聊天两端构建在无共享夹具目录的临时工作区通过，真实 CLI／TLS／SQLCipher 回环四项通过。CLI 更新测试、帮助输出、Clippy、服务端配置用例及 148 份文档检查通过。客户端定向 Flutter 回归通过 47 项，一项按条件跳过。

### 聊天开放接口直接迁移（2026-12-02）

外部查询收敛为 `group-overview` 和 `unread-by-key`。群概览从同一条群记录读取群名、本人角色和未读数。未读查询接受聊天列表的 `key`，一项精确权限覆盖群聊和私聊。旧操作、处理分支及夹具已迁移。接入示例使用受信账号 CLI，图形组件桥接待相应用例。 [开放接口与迁移](../../plugins/chat-ts/docs/extensions.md)

本机真实 CLI、TLS、worker 与 SQLCipher 回环的 4 项聊天集成测试通过。覆盖新查询、旧作用域拒绝、非成员拒绝、插件启停与恢复、私聊未读从 1 变为 0、会话结束后拒绝，以及正常账号登录、聊天与注册。SDK 87 项、两端聊天包构建与内置验证、服务端测试 Clippy 和文档检查均通过。

### 窄屏聊天设置与客户端生命周期（2026-12-02）

同一个「聊天设置」视图在双栏窗口显示为右上菜单，在单栏窗口显示为可滚动的底部面板。只有插件返回的菜单回执才保留当前会话的详情位置。聊天设置用一个状态保存菜单与删除确认，置顶和免打扰继续按服务器回执更新。应用关闭共用一次清理，取消工作区同步计时，原生异步回执只交给发起时的界面。托盘插件入口在实例代次和标题相同时复用菜单。

完整工作区检查、Flutter 140 项回归、聊天包构建测试及静态分析通过。macOS 原生测试连续三轮通过，确认 CLI PID 连续、菜单和快捷键保留、重开后请求接续、退出回收。Flutter 引擎退出仍有既有通道关闭日志。macOS 和 Android arm64 Release 测试包通过签名校验。使用说明、界面契约和平台矩阵统一了注册审批、通知、自启动及托盘描述。截图和验证记录位于 `.cache/chat-conversation-preview/`。[会话界面](../../plugins/chat-ts/docs/protocol.md#客户端会话界面)

### 聊天会话菜单、通知与登录项（2026-12-02）

空会话区显示提示和输入框，头像留在会话列表。三点菜单承载置顶、免打扰、查找聊天记录及好友删除确认，群聊另有群详情。聊天声明可选通知权限，工作区同步发现新未读时沿当前 CLI 授权与系统许可投递通用提示。macOS 和 Android 在首次界面就绪后向系统申请通知许可。macOS 登录项允许在系统返回找不到项时尝试注册，临时隔离路径提示移动应用后重开。

完整工作区检查、Flutter 140 项回归、聊天包构建测试和静态分析通过。macOS arm64 Release 和 Android arm64 APK 已构建。用合成会话渲染空状态和宽屏菜单，截图位于 `.cache/chat-conversation-preview/`。两端真实系统通知展示和 macOS 注销后自动启动仍待实机验证。[聊天会话界面](../../plugins/chat-ts/docs/protocol.md#客户端会话界面)

### macOS 托盘常驻与 CLI 交接（2026-12-02）

闲置时关闭主窗口会释放 Flutter 引擎。原生层保留完整托盘菜单、本地 CLI 和有效普通账号的 CLI。重开后接续同一条匿名管道和请求序号，托盘账号动作等待会话恢复并核对账号及服务器配置。工作区活动时保留界面和状态，在途操作结清后可在隐藏状态释放空闲界面。退出应用时由原生层回收 CLI。普通账号的后台公告由系统通知投递，插件通知沿 CLI 授权链和系统许可处理。[系统托盘契约](../contracts/host/client-ui.md#系统托盘)

macOS arm64 Release 原生测试连续三轮确认旧 Flutter 引擎释放、本地 CLI PID 连续、菜单及快捷键保留、重开后请求序号递增，以及退出后 CLI 进程回收。与同一窗口普通隐藏相比，应用主进程 RSS 分别减少 12.9、14.3、13.1 MiB。重开到窗口可见且托盘配置完成分别为 172、176、215 毫秒。样本来自本机未登录测试。Flutter 138 项回归及静态分析通过，覆盖账号动作复核、保留活动工作区和隐藏后自动交接。macOS arm64 Release 测试包通过本机签名校验。引擎退出仍有 Flutter 通道关闭警告。完整原生旅程复现既有的 `missing_control_theme-light`，停在设置场景。后台 CPU、真实通知展示和真实已登录账号的完整托盘旅程待验。日志与 2026-12-01 原方案性能样本位于 `.cache/tray-suspension/`。

默认工作区检查先遇到 CLI 异步适配的时序断言失败。该项在独立运行默认计划时通过，该轮随后有三项服务端启动测试在 worker 的 1 秒交换期限内未收到响应，三项逐个复测均通过。并行负载下的超时原因待查，保留默认计划失败记录。

### 客户端启动、后台与系统通知（2026-12-01）

首帧前并行准备语言包、外观偏好、应用支持目录和 Android CLI 路径。保存的防窥模式继续在首帧前应用。桌面托盘在语言、键位、键盘状态、账号动作与插件入口均相同时提前返回，避免重新构造菜单数据。窗口隐藏时暂停管理员待审轮询，并将尚未开始的服务器恢复留到前台。

macOS 和 Android 移除后台公告开关，公告与管理员待审提醒直接使用系统通知。插件角标仍随入口汇总。插件通知沿 CLI 本次请求、原生系统许可、CLI 执行复核和原生投递完成。通知正文使用应用内预置的通用提示。短暂失焦暂停公告计时器，后台公告查询完成后才安排下一次检查。系统禁用公告通知时不启动后台查询，发现待展示公告并尝试投递后暂停后台查询。

同一 Flutter 夹具连续四次失焦和回焦，额外公告查询由 4 次降为 0 次。模拟窗口隐藏两分钟，系统拒绝通知及已投递两种情况下均无额外公告查询。全量 Flutter 回归 136 项通过，静态分析通过。macOS 和 Android arm64 Release 构建及本机签名检查通过。性能证据位于 `.cache/client-startup/`，通知适配和权限回归位于 `.cache/system-notifications/`。整机冷启动耗时、后台 CPU／内存和真实系统通知展示待实测。[客户端通知契约](../contracts/host/client-ui.md#服务器配置与登录)

### 客户端开机自启动（2026-12-01）

「设置 → 开机自启动」接入 Windows 当前用户的启动项和 macOS 13 及以上的主应用登录项。开关读取系统状态，写入失败后重新查询。macOS 待批准时显示系统操作提示。Windows 只修改与当前可执行文件路径匹配的已注册项，遇到其他目标时提示冲突。新增三项 Flutter 测试，覆盖开启后重新进入设置、关闭、失败回读、批准状态刷新及冲突。静态分析通过，使用现有 CLI 和插件夹具的 Flutter 回归 136 项通过。macOS arm64 Release 构建及本机签名校验通过，Windows x64 runner 交叉编译和链接通过。两端实际注销后重新登录的启动行为仍待验证。验证日志位于 `.cache/launch-at-login/`。[开机自启动契约](../contracts/host/client-ui.md#开机自启动)

### Windows x64 界面测试包（2026-12-01）

在 Apple Silicon macOS 上使用固定版本 Flutter 3.50.1 和 MinGW-w64 交叉构建 0.1.0+0 调试预览，制品位于本地 `client-artifact/ekdys-client-windows-x64-debug-preview.zip`。Windows runner、托盘、文件选择和 URL 打开适配随包交付。启动脚本向 Flutter 引擎传递关闭 Dart VM 调试服务的选项。四个 PE 文件通过 x64 架构与 DLL 导入检查，另核对窗口资源、ICU、界面资源、ZIP 完整性及 SHA-256。macOS 上共享界面静态分析通过，Flutter 测试 117 项通过、16 项按条件跳过。Windows 实际启动、托盘及窗口捕获保护仍待实机验证。账号、服务端聊天和插件执行依赖该平台的受控运行时。标准 Windows Release 构建需要 Windows 主机和 Visual Studio 工具链。[平台矩阵](../clients/platforms.md#客户端目标矩阵) · [构建入口](../../scripts/build/client_ci.py)

### 插件 SDK 分发与执行后端（2026-11-30）

Product checks 在 Linux 矩阵项复用 SDK 构建结果，生成一个面向插件开发者的 npm 压缩包。交付五个文件：公开 ESM、类型声明、包元数据、使用说明及 MIT 许可证。打包步骤在仓库外的临时项目中离线安装压缩包，按包名导入并执行类型检查与运行检查，全部通过后才将归档交付为单独的 CI 制品。[SDK 使用说明](../../sdk/ts/README.md) · [当前打包入口](../../sdk/ts/tools/package.mjs)

宿主将清单选定的脚本入口传给 worker。JS 请求沿用已有线格式。公共运行接口持有单次调用的输入、预算和可选资源，具体引擎由受信 worker 在构建时选择。默认启用独立的 QuickJS 适配器，关闭默认 feature 后，同步调用及对端交互入口均会明确返回后端不可用。Lua 已接通包交付与完整性验证，执行实现和 Lua 插件留待后续。[后端选择](../decisions/0006-rust-runtime.md) · [worker 协议](../contracts/host/worker.md#本地通道与帧)

包发布在创建收据遇到同名文件时曾按固定名称清理，定向测试复现了越界删除。回收现跟踪最多四个已创建的文件句柄，按设备号及 inode 核对后才移除。测试覆盖收据创建冲突、脚本被替换、保留外来文件和撤去本次候选入口。[包发布契约](../contracts/host/package-sources.md)

本机最终 13 阶段工作区回归通过，Rust 1,011 项通过、35 项忽略，TypeScript 87 项、Python 196 项通过。关闭 QuickJS 的独立 worker 测试通过 3 项，6 项标记忽略，其中包含需签名沙盒环境的专项入口。无引擎 worker、普通 CLI 及服务端的生产依赖树均未引入 QuickJS。Flutter 格式、分析及 132 项测试通过。最终 arm64 macOS Release 客户端含 CLI 和 worker，已通过本机 ad hoc 签名校验。SQLCipher 的八阶段产物已编译，该步骤仅准备产物，既有 270 秒整套验收超时仍保留。两次离线打包得到相同 SHA-256，归档为 29,486 字节。仓库外的 TS 插件消费该归档和 `ms@2.1.3`，构建出的 4,693 字节脚本在真实 worker 中验证 UTF-8 计数、`2h` 转换及调用后的撤权。Git 忽略规则以 27 个应排除路径和 11 个应保留路径核对。[自动构建](../../.github/workflows/ci.yml)

macOS arm64 debug 下，包含首次启动的 40 对交替测量中，CLI 完整控件旅程的耗时中位数为 21.883 → 21.781 ms，worker 文件为 3,598,992 → 3,617,664 字节。独立安装相同资源的归档时，32 KiB（48 对）、4 MiB（16 对）、8 MiB（5 对）的峰值 RSS 中位数分别为 4.391、12.344、20.344 MiB，两版相同。安装耗时中位数依次为 25.891 → 25.817、56.950 → 58.309、85.687 → 84.552 ms。针对 4 MiB 首批变慢单独复测 48 对，耗时中位数为 61.670 → 59.958 ms，两版峰值 RSS 中位数均为 12.344 MiB。两个批次的耗时变化方向不同。每次写入新私有目录并核对交付内容。证据位于 `.cache/runtime-backend-20261130/`，远端 CI、低配设备与跨平台性能需分别验证。

### 插件容量、资源所有权与失败恢复（2026-11-30）

插件单项资源上限从 2 MiB 提至 4 MiB、资源总量上限从 4 MiB 提至 8 MiB。压缩归档上限为 10 MiB，展开 TAR 上限为 9.25 MiB。资源数量仍限 32 项，清单为 16 KiB，脚本为 1 MiB，最大展开比例为 128 倍。构建器、SDK、宿主、图形选择器及 worker 按各自职责执行。同一进程从有界压缩输入逐项解码，目录查询逐块校验资源。随包 CLI 的原生输入每次最多传 256 KiB，目录锁由目录选择对象持有。[包来源契约](../contracts/host/package-sources.md) · [worker 请求布局](../contracts/host/worker.md#本地通道与帧)

账号登录、改密、邮件及管理协议按已知长度或帧上限写入受清零保护的缓冲；管理确认摘要分段计算。共享机密信封在打开失败后清零调用方的整块输出缓冲。公告未配置、正常查询为空、读取失败和确认结果未知走不同路径。更新下载独占创建临时文件，已有同名文件保留；写入、核验、同步和关闭完成后才交付。工具链探测沿已有进程组 owner 处理启动中断、超时与子进程回收。客户端插件变更后向 CLI 读取实际目录，读取失败时隐藏旧操作并提供只读刷新。中英文提示、CLI 帮助与文档区分归档摘要、包摘要、提交和刷新结果。[账号公告](../contracts/host/accounts.md#服务器公告) · [数据保护](../contracts/host/data-protection.md) · [客户端安装](../../apps/ekdys-client/README.md#界面与按需依赖)

私有普通文件先校验已打开句柄的类型、权限和长度，再按实测长度加一个探测字节分配。并发增长时，在原上限内转入受清零保护的新缓冲，超出上限则拒绝。macOS debug 构建用相同的 4 KiB 合成文件、64 KiB 上限和同一打开句柄反复读取，8 对交替测量中，每次返回的缓冲容量由 65,537 降至 4,097 字节，每 1,000 次读取的耗时中位数由 253.84 降至 18.15 ms。用例覆盖增长、缩短、空文件及超限一个字节。[私有文件读取实现](../../crates/ekdys-private/src/files.rs)

在同一台 macOS arm64 上，用改前和最终的 Rust 1.99.1 debug CLI 交替安装相同的合成归档，每次写入新的私有目录并核对交付资源的摘要。下表统计中位数，包含首样本。8 MiB 超过旧版上限，仅列新版结果。

| 资源总量 | 样本 | 峰值 RSS（MiB） | 安装耗时（ms） | CPU 时间（ms） |
| --- | --- | --- | --- | --- |
| 32 KiB | 48 对 | 4.531 → 4.391 | 26.814 → 27.655 | 6.558 → 6.534 |
| 4 MiB | 16 对 | 18.531 → 12.344 | 58.752 → 57.012 | 36.325 → 34.734 |
| 8 MiB | 新版 5 次 | 20.344 | 85.699 | 62.357 |

4 MiB 安装峰值 RSS 降低 33.4%。32 KiB 安装耗时中位数增加 0.841 ms，48 对中有 27 对新版较慢。数据来自 `.cache/plugin-allocation-20261130/measurements-verified.json`，同目录的 `measurements.json` 和 `measurements-final.json` 为早期批次。以上测量仅覆盖本机 debug 安装，Release、移动端、Linux 及低配整进程负载待测。

默认 13 阶段工作区通过，Rust 1,007 项通过、35 项忽略，TypeScript 87 项、Python 195 项通过。Flutter 分析和 132 项测试通过。macOS 账户专项还通过 5 项真实 CLI、Swift 桥接、TLS 服务端及插件会话测试，覆盖登录、退出、撤销、连接恢复和账号间插件隔离。压缩归档实测经官方打包器生成，CLI 成功安装并验证含两个 4 MiB 资源的包，聊天两端的归档可重复生成。工作区、客户端及存储专项日志位于 `.cache/project-review-20261130/`。

瘦身后再次通过 Flutter 格式检查、静态分析及 132 项测试，测试资源包中只有三份语言 JSON。移除了未引用的布局组件、七个无调用的文案访问器及四个无读取方的中英文键，语言包说明合入[界面语言契约](../contracts/host/client-ui.md#界面语言)。iOS 启动故事板删除透明占位图后编译通过。Android 昼夜主题经 AAPT2 编译链接，debug、profile 和 release 的实际合并清单均只声明一次网络权限，活动的启动主题引用正确。七个 TS 夹具共用编译选项后逐个对照了输入文件、实际选项和生成脚本摘要，再次类型检查并通过全部 87 项 SDK 测试。另用 `ms@2.1.3` 从 TS 入口打成 4,370 字节的单文件，在真实 CLI 和 worker 中验证了 `2h` 得到 7,200,000 毫秒及随后撤权。第三方依赖的开发边界见[开发插件](../../plugins/README.md#开发插件)。

SQLCipher 八阶段完整验收两次触及原 270 秒总期限。末次前七阶段通过，第八阶段剩余 30.549 秒。按原 worker 和串行负载单独运行，服务端库 596 项通过、28 项忽略（213.527 秒），启动测试 82 项通过、39 项忽略（62.673 秒）。完整运行的第二阶段记录四次 Store 强制终止及四次恢复。另行核对了 11 个可执行文件的摘要、六个供钥进程及文件增长失败后的恢复。SQLCipher 专属的两项 Clippy 问题已修复；三项恢复测试也已校正，重新启用应用后同时核对恢复的状态、额外一次初始化的执行计数、累计耗时与最大耗时。

与 11 月 20 日的逐例诊断按名称匹配，双方均通过的 559 个服务端库用例合计耗时由 155.7 秒变为 155.2 秒。当前通过且未列入当时通过集合的 37 个用例共耗时 57.9 秒，其中邮箱找回和多客户端邮箱流程耗时 23.96 秒与 15.97 秒，包括协议规定的响应或过期等待。旧源码的 240.341 秒和本次分段通过均保留各自的证据身份。当前剩余条件是原串行负载在 270 秒内完成整套验收。

### 客户端与账号

聊天私聊及群聊的新文本按当前服务端屏蔽词规则替换，发送回执、历史及会话预览使用同一份处理后文本。聊天的好友申请数量向上显示在加号、聊天入口及插件导航位置。管理员从专用只读操作获取未过期待审总数，注册、用户以及服务器入口共用该结果。维护计划、公告和更新沿现有可操作入口汇总。登录和注册状态提示框使用常规字重。工作区检查、Flutter 133 项测试、SQLCipher 聊天循环及重开验证、管理员审批计数回环验收均通过。聊天和管理员提示截图使用当前客户端和合成回执。验证证据位于 `.cache/request-notifications/`。[界面契约](../contracts/host/client-ui.md) · [聊天行为](../../plugins/chat-ts/docs/protocol.md)

好友申请的收到和发出列表共用头像及姓名布局，当前动作在对应行派发，绑定同一快照与申请编号。Flutter 定向验证覆盖 320 和 1120 逻辑像素宽度的同意、拒绝和撤回。注册页从认证服务发现读取审批策略，分别提交申请和请求验证码。macOS 原生表单验证了发送申请、取消重开后自动批准、发送验证码、倒计时与免审直达发码。登录和邮件流程均以高对比提示显示当前状态。SQLCipher 账号专项、关闭策略的定向复验与真实回环验收通过。完整原生界面旅程停在主题切换控件的定位，好友申请和登录提示另行使用有界预览与专项测试验证。macOS arm64 与 Android arm64 本地安装包构建及签名检查通过。截图和日志位于 `.cache/account-ui-update/`。[注册界面契约](../contracts/host/client-ui.md#管理页工作区与外壳贡献) · [好友申请](../../plugins/chat-ts/docs/protocol.md#好友申请)

管理员保存发信邮箱前，服务端会连接部署选定的 SMTP 中继验证 TLS、认证和发件地址。验证失败保留原设置。注册页等待审批时自动查询，取消后以同一身份重开会恢复查询。回环验收覆盖了凭据被拒、提交申请、退出注册、管理员批准、同一申请人重新查询及继续登录管理员。macOS 另以原生窗口验证了关闭、重开和自动显示批准结果。旧局域网记录显示管理子进程在启动后 10 分 02 秒提前退出，原日志只保留清理错误。现分别记录请求失败和清理失败。独立回环测试完整运行 30 分钟，以 deadline 正常关闭。两次服务续期后，测试端均重新导入发布的配置，读到原申请已批准，并成功读取管理员状态。SQLCipher 账号专项 158 项通过、8 项忽略，覆盖管理员持锁时注册与查询的繁忙回执、恢复及 SMTP 验证失败保留原值。Android 实机经 Wi‑Fi 使用本次 APK 的 CLI 验证了证书及普通账号服务发现。详见[账号契约](../contracts/host/accounts.md#注册审批)和[手工验收说明](../../plugins/chat-ts/test/integration/README.md#半小时手工验收)。

macOS 和 Android 使用同一份公开服务器配置进入登录流程。CLI 经认证 TLS 发现适用的注册与管理入口，服务端确认账号角色。登录窗口使用「登录」「注册」「忘记密码」三页。注册默认先审批，再验证邮箱并提交自选密码。管理员可在注册审批页调整策略、编辑邮件模板、保存 SMTP 凭据并按需读取申请。普通账号可维护头像和昵称。macOS 原生登录、合成邮箱及双账号聊天已有回环证据。Android 真机及随包 CLI 已覆盖的具体场景见[平台矩阵](../clients/platforms.md)。真实 SMTP 服务商投递仍需对应环境取证。[客户端使用说明](../../apps/ekdys-client/README.md#服务器与账号) · [服务器信任契约](../contracts/host/server-connections.md#共享账号连接)

客户端支持安装、更新和移除插件，包 SHA-256 可选填写，CLI 记录安装摘要并在启用前复核。插件授权可在支持的平台加密保存。权限审阅回填有效授权，首次申请预选必需项。更新、卸载及主动撤销按当前安装作用域处理授权。两端插件管理共用存储弹窗。删除数据须确认，清空缓存直接执行。[插件包来源](../contracts/host/package-sources.md) · [权限契约](../security/permissions.md#当前持久决定的适用范围) · [客户端契约](../contracts/host/client-ui.md#管理页工作区与外壳贡献)

聊天工作区已接入好友申请、私聊与群聊、成员操作、引用撤回、会话搜索、历史双向翻页、免打扰和导航角标。服务端持有加密业务记录，客户端沿当前认证账号打开对应的插件会话。窗口退到后台时释放此工作区。新公告使用受系统权限控制的通知，聊天自动后台事件和通知推送仍待接入。[聊天界面](../../plugins/chat-ts/docs/protocol.md#客户端会话界面) · [后台行为](../../apps/ekdys-client/README.md#文件拖放与托盘)

### 性能与后续验证

macOS 客户端使用 Skia Metal。在同一 arm64 Release 和未登录配置下，四组交替启动中，GUI 启动峰值 physical footprint 中位数由 139.6 MiB 降至 85.2 MiB，峰值 RSS 中位数由 151.8 MiB 降至 132.0 MiB。随包 CLI 的 physical footprint 中位数约 1.4 MiB。首帧中位数由 659 ms 增至 763 ms，Skia 最慢一次为 2.28 秒。已登录会话与托盘驻留内存仍待测量。[原始测量范围](history/clients.md#共享客户端与聊天的后续批次) · [macOS 渲染设置](../../apps/ekdys-client/README.md#构建与检查)

客户端启动只校验当前主题的图片，切换前校验目标主题。CLI 插件目录扫描逐块核验资源及摘要。12 个合成包、总资源 48 MiB 的 macOS Release 交替测量中，CLI 峰值 RSS 中位数由 6.97 MiB 降至 3.02 MiB。该结果覆盖目录扫描。主题、资源读取和各阶段回归的原始结论见[后续批次](history/clients.md#共享客户端与聊天的后续批次)。

Flutter 客户端与性能专项按[路线图](roadmap.md#固定优先级)各自推进和取证。正式分发与安装在参考客户端验收之后。严格 25 ms 门槛和此前失败见下方剩余交付出口。

Linux aarch64-musl的计算边界与硬资源组合，在实际Linux内核及完整参考旅程中已有参考验收。读取请求前核对身份、匿名通道／标准端点、实际继承FD和真实procfs；安装父线程死亡SIGKILL、64MiB不可提高的地址上限与默认拒绝过滤。缺失机制或核验失败均在消费请求／创建VM之前拒绝。原生见证新增self-exec、父进程信号／内存、设备、共享内存、复制通道与恢复dumpable反例，均要求明确SIGSYS，并逐项核对回收和新合法调用。规则由[worker契约](../contracts/host/worker.md#linux计算进程的系统调用隔离)维护；不改变逐调用新进程／新VM。

M3 的隔离参考目标为 Linux；macOS 的隔离验收覆盖第一方参考组合。完整 IPC／容器残留、不可解除内存和意外宿主死亡寿命按目标单独核对。此前完整参考验收是测试可执行文件内的真实server／客户端／SQLCipher组合；本批另补独立服务进程的邮箱和媒体旅程，范围见下方收尾记录。两者均不授予物理NAS、独立系统保管、任意第三方开放或长期资格。应用128MiB cgroup由测试监督器施加；64MiB worker地址空间与RSS分别计量，不能互换。

此前启动逻辑与最近客户端构造／性能结果以[客户端排查](history/accounts-peers.md#客户端构造与发送前迟到排查)及[启动重构](history/accounts-peers.md#worker启动准备的局部重构)为准。最新完整资格保留原QEMU9.1.1／Linux6.18.63-0-virt、`preempt=full`、512MiB／2vCPU、原安全限额及真实TLS／SQLCipher组合；逐轮原始值、全部分母和历史失败分别保管，不冻结不合格最佳基线。

M3公开SDK／生命周期、Linux参考隔离与硬资源已有证据；严格25ms资格与合格性能基线仍未闭合，初始化历史未归因继续观察，暂不阻断验收。当前P2P交互执行已补齐阶段与原因诊断，见[错误溯源记录](history/server.md#p2p交互执行的错误溯源)；此前两次异步旅程失败仍保留，不能把诊断增加或后续通过称为根因修复。历史性能、启动、网络及补验结果保留在对应批次，实体NAS、其他OS、长期及独立系统保管不由本机结果外推。

M4 的账号与设备生命周期、邮箱工作流、本人和共享媒体及独立当前状态已有受限实现，范围按[账号契约](../contracts/host/accounts.md)和[媒体契约](../contracts/host/media.md)核对。远程管理员及有限部署监督已有真实进程回归；多客户端有限持续准入及独立媒体装配已完成实际进程回归和适用完整检查，正式公网与长期部署资格继续按[剩余交付表](#剩余交付出口)逐项核对。

## 剩余交付出口

按[合并单元](roadmap.md#合并交付单元)组织，每个交付单元包括生产实现、适用验收及进度记录。下表列出各单元待验证的流程、目标平台和完成条件。

Linux参考隔离与整进程硬资源两项出口已在所选范围关闭，见[Linux参考记录](history/performance.md#linux参考组合与回复背压修复)：aarch64-musl／指定内核的请求前边界、原生拒绝与恢复、不可提高64MiB地址上限、宿主死亡终止及512MiB参考组合已验。macOS 的运行隔离证据覆盖第一方参考组合。实体 NAS、其他架构／OS、加载／部署防替换、独立系统保管及长期资格按各自目标核对。上述已验出口移出剩余表，不作为新增待办。

2026-11-20 的收尾批次完成了远程管理、控制文件当前状态、多客户端邮箱及独立媒体进程的本机回归，原完整适用检查用时 240.341 秒，适用总期限为 270 秒（[收尾证据](history/server.md#多客户端邮箱与独立媒体进程收尾)）：远程管理员通过原会话、原Host和实际子进程完成状态／启停／重启、权限批准／撤销、精确计划选择及包发布；独立状态扩展到管理员和`--current-files`保护范围内的配置、授权／历史、启动凭据、供钥及本地恢复。受保护进程每次启动显式激活，失效／未知退役、原grant不恢复。原本地静态摘要入口仍存在，不能在未加保护前缀时声称有在线防回滚。独立服务自身保管、整体快照回滚及长期运行资格继续列入外部范围。

该批的原 13 阶段基础检查、最终源码的实际CLI管理／媒体／邮箱进程、Linux实际媒体／邮箱组合、可选媒体严格检查及账号／邮件真实窗口补验已通过。原生完整八阶段采用 270 秒总期限，在240.341秒内通过；四次Store SIGKILL／恢复、十一项产物及全部原用例保持，密码派生、持久同步、业务期限与性能标准未变。此前240秒失败保留，不能以本次通过改写历史。首轮性能30阶段已完成，29通过／1个soak失败；11个正常混合请求超过25ms，最高36.854ms，另见[逐条数据核查](history/server.md#非gui功能验收后的首轮性能与逐条数据核查)。基线未冻结，长尾未修复；正式产品、外部资格、GUI及后续业务不在本次关闭范围内。

当前顺序与尚需完成的完整流程只登记于下表；正式分发安装的完整交付在GUI后，安全更新基础随功能推进。已有实现不重复建设，缺环境只限制对应资格。

| 顺序与范围 | 当前尚需完成的完整流程 |
| --- | --- |
| 目标平台资格：其他媒体平台 | 所选Linux以外的服务端媒体隔离和适用运行资格按实际部署目标取证，缺少必要边界明确拒绝；客户端播放后端随GUI／播放选型评估，优先系统／工具包能力，不预设全部客户端安装FFmpeg。正式组件安装更新与下方分发单元共用，runtime_admitted:false保持 |
| 外部资格 | P2P跨设备／网络切换、实体NAS、其他OS与长期；真实邮件收件、独立当前权威、签发与GitHub真实执行只由对应环境提供证据，所需公开材料见[外部输入](external-inputs.md)。秘密继续通过[私密终端向导](private-setup.md)在操作者终端输入，不在聊天或报告提供 |
| 当前：账号与应用装配 | 注册、普通登录、插件会话和聊天管理员名单已共用账号目录。待在独立应用装配中连续验证真实 SMTP 收件、验码后新账号进入聊天，以及用更新后的目录摘要受信重启。Android 随包 CLI 的合成注册与找回已有真机证据，原生表单的端到端旅程待验。 |
| 当前：原生存储完整验收 | 第七阶段曾耗尽总期限；准备产物后复验，第六阶段出现 worker 调用超时。各项分段回归通过，整套限时回执待取得。 [最新记录](#全仓整理与本机回归2026-12-02) |
| 当前：性能专项 | 首轮完整矩阵29／30阶段通过，混合soak一轮11个请求>25ms、最大36.854ms失败。已删除CLI动作payload重复构造，解析CPU下降15.9%–38.1%；原负载与全部分母保留。新macOS诊断中一条31.704ms异常有26.159–26.163ms在worker进入main前，入口后仅485µs；另有检查阶段墙钟／CPU差异，不能归于单一加载根因。链式重定位四轮CPU收益约1.2%，未采用；首样本与23次准入拒绝保留，见[最新排查](history/server.md#worker入口前长尾与重定位格式对照)。下一步在所选Linux参考对齐异常与调度记录，或验证针对该异常的修复。正常混合逐轮p99及全部max≤25ms和合格基线仍未闭合，10ms为优化目标；全部历史失败保留，初始化非阻断观察 |
| 当前：GUI／本地桥接 | 参考宿主可用于编写插件。仍须完成图形 P2P、后台插件租约及各平台安全保管／运行验证，范围统一见[客户端开发基线](../clients/platforms.md#客户端开发基线)。 |
| GUI后：正式分发与安装 | 最终GUI资源、安装器、平台签名／公证、完整升级／迁移及恢复；正式根治理／全局最新和撤销／防整体回滚、插件升级事务、其他目标原生准备和正式CI／发布资格。已有签名包／原生更新事务、本机静态布局及macOS固定SQLCipher准备／原完整存储CI／候选配置复用 |

P2P 最大载荷转换和 worker 夹具修复保留在[原验证批次](history/server.md#账号媒体与独立预算接线)。历史调度、初始化长尾和未归因的 P2P 失败按各自证据继续跟踪。

### P2P剩余闭合点

基础直连、签名CRL、逐次Host批准、加密配对及设备证书连续性继续有效；本批纯P2P与服务器账号分离，不把统一账号强加为直连前提。当前按以下能力核对生产实现及证据：

| 范围 | 当前状态及完成条件 |
| --- | --- |
| 按需账号／设备当前权威 | 已实现选定在线目录、新鲜状态查询、撤销及新代次恢复；普通用户状态服务限本账号。实际CLI→目录→P2P→续算链路已在macOS及所选Linux验证；独立部署唯一激活仍待验，不声称历史副本全球撤销 |
| 隔离异步插件运行时 | 真实插件在原worker内await与续算，原Host、票据及最终回收已接通；既有macOS完整计划与所选Linux真实续算保持原证据；E-PLUGIN-MEDIA-40两次原并发计划在同一异步旅程失败，独立定向及后续测试补验通过不核销原失败，根因须继续定位，当前已补齐[阶段／原因诊断](history/server.md#p2p交互执行的错误溯源)，诊断本身不等于修复。安装端UI／平台生命周期另验 |
| server／P2P共同事件 | 原Engine、请求号、Host／状态与扩展共享；CLI无需server进程。固定本地主体、server-only拒绝、原input及unknown规则保持，实际双CLI旅程已通过；其他正式业务与远端账号入口另验 |
| 网络与整进程资源 | 已交付路径通过macOS回环与Linux512MiB／128MiB cgroup参考组合；显式事件接入及交互worker错误边界的最新证据见E-CLIENT-PEER-ADMISSION-14，短旅程RSS采样局限见各批记录，跨设备、公网／网络切换、移动端及实体NAS分别待验。同步调用和 Node 控制器的历史测量仅覆盖各自的执行路径 |

当前总清单与实施顺序只维护在本节开头，P2P表仅细化本单元的资格，不另维护第二套剩余计数。

## M2交付单元状态

实施范围和验收条件只在[路线图](roadmap.md#m2步骤与依赖)维护。下面按当前两个单元登记实际基础和缺口。

| 交付单元 | 已有实际基础 | 尚未闭合的主要行为 |
| --- | --- | --- |
| M2-1：可信状态与数据恢复 | 稳定身份／管理员证明、签名策略／检查点、持久决定／有界历史／归档与精确恢复；受保护启动、供钥记录及调用者证明、进程与peer交付、系统凭据消费及显式写入；SQLCipher命名空间／配额／CAS、Host双重授权、锁／冷解锁、完整副本／交接／新目录重建；原目录及正常根移除后恢复、文件增长失败恢复已有本机实证；恢复副本接收确认、丢回执确认及真实数据库恢复组合；共享写入显式close和部分写失败清理；根与快照联合更换保留原caller／signer并完成真实Recovery消费及新启动 | M2 收尾时本机故障、恢复、资源与原生八阶段验收通过。当前源码的原生八阶段总时限见[本轮存储验收](#插件容量资源所有权与失败恢复2026-11-30)。共享容量及 EINTR 修复保留。初始化偶发问题尚未归因，列为非阻断观察项，复现后排查。实际备用保管、旧根／全局副本处置、launcher／独立账户、TPM／当前选择及回退拒绝保持目标验收，O-02／O-04／O-08约束范围 |
| M2-2：受控数据与任务 | 有界事件／执行、内存RecordStore可选压缩／认证后有界解压；公开记录读写／CAS及私有事务回执；独立事件日志发布／查询、已提交同键重复确认／冲突拒绝及同库新owner新批准恢复已验证；公开input／data／event／upload的入队前期限、协作取消及原预算接线已验证；固定修订分段读取与完整下载已有回归，已有64KiB有界上传／一次CAS提交及SDK消费者；产品SQLCipher共享codec、逻辑配额／范围／备份一致性见E-PRODUCT-COMPRESSION-01；事件专属进程故障／原key对账及真实Release小记录三类负载见E-EVENT-RECOVERY-LOAD-01；SDK下载ID与失败清理见E-CODE-REVIEW-01；data／事件共享选择、最多两条按需Rust计算线程复用及panic／撤权恢复见E-CALCULATION-THREADS-01 | M2收尾当时的本机公开通路组合通过：standard177／177、分类p99/max19.381ms；soak977／977、分类p99 17.015ms／max44.351ms；stress1297＝330尝试＋967未启动，330＝320成功＋10unknown，原／新owner事件及完整恢复成立。原p99 25ms／max100ms保持；后续源码的最新签名负载以页首记录为准，旧结果不授予当前性能资格。历史失败、更长流式、独立后台、低配／长期与目标设备分别保留 |

M2-1、M2-2都随实现验证拒绝、故障恢复和资源行为；M2-2不承接前一单元推迟的安全测试。恢复副本接收确认已通过本机验证；这只关闭该接口的认证／同步行为，不关闭独立保管或目标平台要求。Apple及其他设备保留项只限制对应目标资格，未复现历史失败保留原证据，不反复作为无关实现前置。

## M1 出口与保留项

按[原RF-01–RF-03](roadmap.md#m1参考基线)及[逐项收尾核对](m1/closeout.md)完成限定范围出口，M1收尾已有实际原生恢复和完整回归。

| 出口 | 当前结论 | 后续适用门槛 |
| --- | --- | --- |
| M1收尾通路尾延迟与资源 | 当时同一生产源码/Release的standard/soak均通过，p99均14.5ms；首次分段诊断完成 | M2源码已改，本机记录成本及此前debug浏览器功能smoke保持各自身份，当前M2功能覆盖发布/对账/CLI/TLS在线策略/同文件重启及加密归档，未重测Release浏览器性能；旧资格不外推，历史原因未知项保留 |
| RF-01/02参考选择及组合 | 交付/执行、离线/更新、可见性/授权、SQLCipher、独立恢复与独立native隔离最小实证已取得 | Keychain成功组合保留；外部根保管/epoch新鲜、产品恢复及worker隔离在相应能力采用前验收 |
| RF-03整体出口 | 九份受限Reviewed、受影响恢复接口/所有权/错误顺序与证据身份核对完成，M1收尾完整回归通过 | M1有限验收成立；同任务复核不是独立安全审计，其他平台和产品资格另验 |

Apple 签名及相关资格仍待验收。M2 正式持久化、M3 不可信插件执行和 M4 安装端分别满足对应安全条件后开放。

## 状态与证据规则

| 状态 | 含义 |
| --- | --- |
| 未开始 | 尚无对应实现；可以已有需求或 Draft 设计 |
| 进行中 | 已有实际工作，需标注范围、下一步与当前证据；不能仅因列入计划而使用 |
| 待验收 | 产物已准备，但适用检查、审查或环境证据不全 |
| 已验收 | 在明确版本、环境及范围内满足退出条件，附可复核证据 |
| 阻塞 | 记录具体依赖、影响范围、下一动作和任务实际责任主体；不阻塞其他独立工作 |
| 待复核 | 依赖、平台、契约或安全边界变化使旧证据可能失效 |

规范文件可记录为「已建立，执行效果待验证」，不能据此标记产品里程碑已验收。Draft、ADR Accepted、代码存在、构建通过、可运行和正式支持是不同事实。

不填无依据的完成百分比、排期或人员任命。恢复实施时再登记实际任务负责人；一人可兼任多个职责，状态依据产物和证据而非投入时间。

## 里程碑台账

阶段编号对应 [路线图](roadmap.md)，M0–M8 保持稳定；拆分任务在里程碑下登记，不通过改编号掩盖范围变化。

| ID | 阶段/范围 | 关键需求映射 | 依赖 | 交付与退出证据摘要 | 当前状态 |
| --- | --- | --- | --- | --- | --- |
| M0 | 规范与协作基线 | R-01–R-21，重点 R-09/R-18/R-19 | 建立工程及验收规范 | 规范、导航、ADR、模板和检查工具；本地链接/范围检查及交叉审查，流程执行效果留待实际迭代 | 规范已建立并经本轮交叉审查；文档检查见 E-DOC-01，持续维护设计 |
| M1 | 选型、参考环境与关键契约 | R-01–R-07、R-09–R-17、R-21 | M0 及本阶段相关未决项 | 九份受限契约Reviewed，参考选择/最小组合、资源和RF-03核对完成；M1收尾轮独立恢复18组原生与完整M1通过，其余目标范围待验 | 已验收，限本机第一方参考范围；见E-M1-ACCEPTANCE-01/E-STORAGE-RECOVERY-01及收尾核对 |
| M2 | 通用安全核心与数据保护 | R-01–R-03、R-06、R-11–R-12、R-15–R-16、R-21、R-23 | M1 中身份/传输/存储/密钥相关契约 | 受信引导、细分授权/批准记录与撤销、认证加密、封套、受控加密存储/任务/事件、密钥生命周期；失败拒绝、恢复与资源证据 | 本机第一方参考范围有限收尾验收，见E-M2-TAIL-01；该收尾身份的混合25ms／100ms与原压力／恢复及两完整计划通过，当前M3参考产物的性能另按页首结果判断。初始化问题继续观察，暂不阻断验收；正式目标保管、其他平台、低配／长期资格保留，未声明完整产品或全平台支持 |
| M3 | 插件系统、SDK 与隔离 | R-01、R-06–R-07、R-10–R-14、R-16–R-17、R-21 | M1 中 SDK/执行目标/能力契约；与 M2 边界对齐 | TS 构建/JS 兼容、manifest 必需/可选权限、受信申请、公开能力、依赖/冲突、启停/扩权确认、有界调度和隔离验证 | 进行中；显式依赖、失效回收、显式订阅／SDK分发和有限停机包替换／扩权重确认已通过本机验证，见E-M3-PACKAGE-PUBLICATION-01；与M4沿公开调用链合批，本机第一方公开组合／故障回收已关闭，见E-M3-LIFECYCLE-EXIT-01；强隔离优先验收 Linux／NAS，Linux参考组合的强隔离与硬资源通过E-M3-LINUX-REFERENCE-01；最近固定资格仍超过25ms，长尾稳定与完整最佳基线未闭合，最终结果见[当前结论](#当前结论与下一步)，M3尚未收尾。macOS暂限现有第一方，不具备不可信插件开放资格 |
| M4 | 参考安装客户端、统一账号与游客模式 | R-03–R-06、R-10–R-12、R-15–R-16、R-21、R-24–R-26、R-30 | M1参考环境／绑定／UI契约及O-02／O-14；与M2/M3协作 | server本地CLI管理认证及ekdys-cli账号／邮箱验证、不可变管理员初始化及凭据恢复；GUI仅经CLI完成图形交互和受控容器／游客呈现，其他未准入连接拒绝并替换合成Cookie认证 | 进行中。远端普通账号和管理员进入各自的受控会话，Flutter 已接入参考平台的登录与注册。业务、安装端安全保管和部署资格见[当前进度](#当前结论与下一步)及[剩余出口](#剩余交付出口)。 |
| M5 | 聊天第一条纵向流程 | R-01–R-07、R-10、R-12–R-16、R-24–R-27 | M2＋M3＋M4账号及参考组合汇合验收；相关聊天契约Reviewed | 公开SDK交付房间／成员、发送／持久ACK、两个隔离已登录安装客户端上下文互通、历史／重连／同键去重；认证遵循安装端统一账号边界 | CLI 和原生账号桥已通过双身份合成私聊与群聊；双窗口及跨设备图形旅程待验 |
| M6 | 聊天完整首轮验收 | R-01–R-07、R-10–R-16、R-24–R-28 | M5 | 好友／群聊／表情包、默认有界转码图片／视频、原字节文件、管理员公告及权限／委托、过载、崩溃、升级、加密恢复、兼容及性能 | 好友、群、引用、撤回、搜索等功能已实现。推送、后台、媒体及完整可靠性仍待验收 |
| M7 | 声明平台完善与发布准备 | R-01–R-07、R-11–R-12、R-14–R-16 | M6；拟发布平台/版本和范围明确 | 拟声明安装平台的体验、生命周期、无障碍、安装/更新、凭据/密钥、恢复、安全及兼容证据；发布授权与恢复方案 | 未开始；五个安装端均未声明支持 |
| M8 | 远程控制 | R-01–R-03、R-06–R-07、R-10–R-16、R-20 | M6、O-11/F-10 | 设备、同意、原生提供者、E2EE、撤销及平台证据 | 暂缓实现 |

M2、M3、M4 可在 M1 的相关契约明确后交叠推进，依赖某项安全或接口证据的部分仍须等待；三者汇合验收后进入 M5 聊天纵向切片。

M6 后 M7 与 M8 可并行。M8不必等待五个安装端全部支持，但不能抢在聊天完整首轮验收之前；AI Agent Harness、音视频播放或远控若进入某次发布，仍须通过该发布适用的 M7 门槛。

M7 只验收拟声明的系统、架构、原生渲染后端与版本，不能把所有目标未完成解释为禁止受限范围首发，也不能把受限首发写成五个安装端支持。

表中列主要需求映射；R-09/R-18/R-19 的流程、真实进度和当前文档一致性贯穿每个里程碑，R-17 适用于其中实际执行插件的目标，不从目标列表推导所有端均运行脚本。

## 模块状态与下一证据

| 模块/产物 | 里程碑／交付单元 | 当前实际状态 | 下一项可改变状态的证据 |
| --- | --- | --- | --- |
| 规范、模板、检查工具 | M0 | 已建立；当前概念设计经交叉审查 | 后续变更重跑文档检查；相关契约评审，实际迭代后验证执行效果 |
| 技术/参考设备、正式接口 | M1 | 九份受限契约及独立恢复接口Reviewed；参考选择、最小实证与RF-03完成，生产技术尚未全部冻结 | M2–M4按正式身份/供钥/产品恢复/隔离及呈现实现补齐对应契约和资格 |
| 第一方事件通路 | M1组合取证 | M1同源Release标准／持续负载全正确及p99均14.5ms保持原身份；M2当前混合负载、压力核算及完整恢复通过见E-M2-TAIL-01 | M3新增源码不能沿用旧Release性能资格；后续按实际改动测量，其他设备、低配／长期及未归因初始化观察单列 |
| 主体、授权、控制面、受控原语 | M1 探针 → M2 | 已有安装/同意/启停/票据及最终复核，M2宿主授权锁/明确恢复、显式主体/来源认证、独立当前摘要、管理员证明、签名跨启动撤销、在线单向收紧、正式发布和显式结果对账已验证；机密管理员策略与逐项持久决定/有序历史/受信核查/整体锁/恢复与停服精确加密归档已接入，认证转存／跨owner恢复组合已验证，受保护启动凭据消费式接收、加密记录认证／供钥记录主密钥重封装、独立进程供钥、共享目录lease显式释放及记录绑定调用者证明／独立精确选择已有本机实证，无根拒绝记录及真实响应路径、保根身份更换及Rust真实fetch控制器／原请求绑定已有本机旅程；系统供钥记录消费和离线管理、OS接收者核对及独立恢复已有本机实现；独立保管、部署launcher／账户与目标系统恢复资格未验收 | 独立根／钥／最新配置和状态期待的实际保管交接、已泄露根与全局旧副本处置；账户、永久历史政策按O-02／O-04／O-08收敛 |
| 受控多记录SQLCipher适配 | M2-1 | 命名空间／配额／CAS、Host双重授权、单owner连接／候选、锁冷解锁、备份／交接／新目录恢复及适用故障均有本机实证；当前原生八阶段、四Store SIGKILL、密钥交接／文件增长恢复通过，见E-M2-TAIL-01 | 本机第一方有限验收成立；独立根／当前期待保管、全局旧副本处置、正式部署和其他平台继续待验。初始化问题尚未归因，继续观察，不重复列为本机收尾出口 |
| 可选压缩与有界解压 | M2-2 | 内存与SQLCipher共用RAW／LZ4、认证后有界还原、逻辑配额／范围／备份一致性及WSS恢复已有实证；公开写入保持Disabled；M2最终标准／持续及压力核算恢复通过，见E-M2-TAIL-01 | 按真实净成本决定启用；无网络压缩／无界流，不把历史启动／调度长尾归为解压成本，其他设备／低配／长期另验 |
| 传输加密、静态加密、密钥 | M1参考 → M2 | 回环TLS1.3、独立内存KeyOwner及SQLCipher4.20.0/CommonCrypto组合；销毁原DEK后的独立恢复真实通过。现代macOS供钥候选缺签名资格，已有可选多记录受控适配及有限Engine／实际服务接线；本机固定入口发布、未轮转及两次轮转历史新目录重建已有实证，产品根保管／外部当前权威及全局旧副本退役未完成 | 独立根／最新期待的实际保管、已泄露根与全局旧副本处置、其他存储落点及目标系统资源资格；已有封套／轮换／备份／恢复不重复列为待实现 |
| 细分权限、同意与管理入口 | M1 探针 → M2–M4 | CLI 与 Flutter 已有必需／可选权限的同意、拒绝及撤销。逐项加密持久决定、整体锁和历史恢复已有参考验证，运行授权仍按当前会话重建 | 图形持久授权所需的平台安全保管、平台同意、升级及完整效果审计 |
| 插件宿主、SDK、沙盒 | M1 探针 → M3 | 同步JS、逐调用worker截止／取消／回收、公开data／event及精确包准入已运行；M3显式依赖、投递失效回收、事件订阅冲突拒绝、SDK分发、有限停机包发布／扩权、worker对象解析及VM未交付输出清理已验 | Linux参考强隔离与硬资源已验；最近严格25ms固定资格失败，长尾稳定／合格最佳基线仍待闭合，10ms继续作为优化目标；其他OS与正式部署资格分别待验。CLI／GUI安装消费者属M4，公开组合复用E-M3-LIFECYCLE-EXIT-01 |
| CLI 客户端运行时、GUI 与本地接口 | M4 | Flutter 共享外壳与受控本地插件桥接已实现，macOS／Android 有普通账号图形流程。CLI 具备受控连接、设备管理和逐次同意的 P2P 参考流程 | 在线授权持久保管、图形实时消息和 P2P 接线、平台会话及安全保管资格。按合法入口、未准入拒绝、撤销／故障和恢复验证 |
| 聊天包及客户端领域组件 | M5–M6 | 安装端工作区支持宽窄屏。好友、群成员管理、按群 ID 申请和审批经插件工作区接入。文本收发、引用、撤回、搜索、补拉、已读及会话摘要已有本机参考回归。普通账号 TLS 长连接覆盖直接装配和独立应用进程 | 独立部署及跨设备验收、实时推送、后台通知和附件 |
| 平台适配、签名、更新/发布 | M7 | 签名包核对、原生更新事务、SQLCipher准备及CI配置已有实现和本地证据；完整安装端资格与正式发布尚未开始 | 拟声明平台的完整证据与发布门槛；已有更新基础不重复建设 |
| AI Agent Harness | 独立工作区（R-08） | 桌面直接调用与 TLS 回环已验 | 验证本机 CLI 执行、流式回执及受控工具 |
| 内置音视频播放 | M4 | 客户端已接入附件读取、播放、暂停和定位。macOS 与 iOS 复用 AVPlayer，Android、Windows 分别使用平台 MediaPlayer，Linux 使用 GStreamer。可选的[服务端预览](../contracts/host/media.md)单独部署 | O-12 按实际平台验证格式、系统解码器、授权、停止和低配预算 |
| 远控及按需原生提供者 | M8 | Draft 用例；未实现采集/传输/输入 | 参考角色/OS 权限、同意/独立停止、全链路保护/E2EE、旧输入失效、弱网/中继与资源证据 |

受控第一方验证不自动要求已经开放任意第三方插件；它也不证明沙盒合格。开放不可信代码必须按实际执行环境单独通过隔离、权限、资源与恢复门槛。

## 安装客户端进度快照

各安装端的实现、构建与实际运行范围见[客户端目标矩阵](../clients/platforms.md#客户端目标矩阵)，逐次产物和实测见[客户端与账号验证记录](history/clients.md#客户端及账号近期历史批次)。

2026-12-06，iPhone 18 Pro／iOS 27.0 模拟器验证了浅色和深色冷启动。石巢标志的 520 毫秒动效采用裂隙描线、两片石壳展开、右钳外摆、停顿和复位，随后由 Flutter 主界面接替。Android 开屏资源通过 AAPT2 编译和链接，设备端仍待验证。检查更新弹窗显示当前与可用版本、更新说明、安装包信息和下载进度。Flutter 静态分析通过，默认回归 166 项通过、16 项按条件跳过，更新相关 16 项复验通过，覆盖窄屏大字号下说明滚动与底部操作位置固定。验证日志位于 `.cache/startup-update-20261206/`。[移动端开屏](../../apps/ekdys-client/README.md#移动端开屏) · [客户端更新](updates.md#flutter-客户端构建与发布)

同日，开屏动效改为 620 毫秒，加入标志收拢、弹开和展开时外扩的双弧。iPhone 18 Pro／iOS 27.0 模拟器录得深色冷启动。Android 新资源通过 AAPT2 编译和链接。服务端归档和原生签名更新迁入 `server-v<版本>`，产品发行提供客户端整包与独立 CLI 归档。原生更新、客户端附件名及发布脚本均只识别当前格式。仓库全量检查复跑通过，首跑 worker 时序用例失败未复现。收尾的发布脚本 20 项、原生更新 9 项、Flutter 更新 16 项通过。GitHub 发布与 Android 设备播放待验。[服务端快速部署](../../apps/ekdys-server/README.md#快速部署) · [服务端发布工作流](../../.github/workflows/server-release.yml)

同日，下载控件移到「关于」的版本行，使用图标暂停、继续或取消。Flutter 默认回归 168 项通过、16 项按条件跳过。Android 系统安装入口通过 Release Kotlin 编译与资源检查，设备安装仍待验证。

2026-12-07，更新只需一次应用内确认，随包 CLI 通过客户端整包更新。默认显示与版本行等宽的进度条，展开显示速度与操作。Flutter 回归通过，Android 实际覆盖安装仍待真机验证。

## 更新与近期动作

2026-11-30 较早一次仓库整理的 M1 完整 13 步通过。Rust 1.99.1 工作区结果为 1001 通过、35 忽略，TypeScript SDK 87 项及 Python 工具 191 项通过。Flutter 静态分析和带同源码 CLI、worker、聊天包的 128 项回归通过。文档检查覆盖 146 份 Markdown，并在只包含拟纳入 Git 的文件副本上通过。首次完整检查发现默认功能组合的账号投影覆盖缺口、过时的协议夹具及将执行统计视为跨重启状态的断言，修正后复验。原始日志位于 `.cache/project-cleanup-20261130/`。

1. 本机第一方参考范围M2有限收尾通过，当时standard／soak／压力及完整功能计划按原证据验收；该批使用的门槛为混合 p99 ≤ 25 ms、最大值 ≤ 100 ms。当前M3所选Linux参考目标及macOS历史签名负载只按[当前结论](#当前结论与下一步)和对应产物判断，不能将M2历史通过写成当前性能通过。
2. **重点观察、非阻断：初始化一秒零响应未归因，此前项目整理批次的原生检查已复现。** 每次测试关注复现，复现则保留同次child／阶段报告，排查并修复；未复现只记录事实。原1秒期限、取消与显式回收语义保持，不作业务重试。
3. M3已验增量、当前实现及剩余退出条件只维护在[当前结论](#当前结论与下一步)和[退出条件](#剩余交付出口)，避免在近期动作重复旧状态。有限停机发布／扩权及所选Linux参考隔离已验，其他OS隔离、完整升级迁移和参考安装端分别验收。
4. M4受限远端普通密码／设备会话、本人设备管理、本人密码轮换、本人／共享媒体预览及共享政策私密管理入口已接通；下一条流程和当前缺口统一按[交付出口](#剩余交付出口)核对，不另维护第二份排期。每条继续验证撤销／未知／恢复及适用平台，不以更多函数或诊断代替完整流程。
5. Apple签名／系统保管、独立保管、其他设备、低配与长期资格保持原范围；缺环境不转写为通用Rust核心的重复前置。目标部署采用相应能力前完成其安全与恢复验收。

验收口径遵循[验证规范](verification.md)，维护入口见[文档导航](../README.md)。
