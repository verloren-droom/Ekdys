# 可选媒体组件

客户端内置音视频播放。服务端可按需安装 `ekdys-media`，由受信 Rust 宿主生成有界预览。插件通过 SDK 声明所选记录，宿主核对授权并交付结果。业务插件不能加载原生解码后端。

[组件边界](../../architecture/overview.md#插件组件与宿主能力) · [构建](../../development/media.md) · [部署](../../development/local-servers.md#独立服务进程的插件媒体装配) · [验证记录](../../development/history/server.md#可选媒体组件构建)

## 界面呈现与服务端预览

共享界面负责播放、暂停、定位与当前状态显示。平台适配负责选择原生视图或纹理、转换播放命令及状态、回收已失效的原生播放器。客户端呈现获准交付的有界媒体结果。认证、受控读取、权限和连接由 CLI／Rust 宿主持有。原生呈现或解码适配只接收本次获准的数据和受控参数。

控件用 `media.player("intro.mp4")` 在 `view.media` 声明包内音视频。声明只含 `resource`，引用当前插件已经准入的 M4A 或 MP4 资源。普通控件可声明一个播放器，会话附件沿用附件入口。CLI 从当前快照补充 `bytes`。用户展开后，客户端发送 `media_read`，只带 `widgetId` 和 `revision`。Rust 宿主按当前声明检查容器、轨道和自包含引用，返回 `media_info`，其中 `audio` 表示是否含音频，视频另含 `width` 和 `height`。同一修订只保留校验后的轨道信息。

通过校验后，在同一请求中附带 `range: {offset, length}` 可读取一页以内的原始字节。宿主拒绝越界和过期请求，在读取前及交付前复核授权。响应 `media_data` 携带原控件、修订及 Base64 字节。两种读取均不启动脚本、不改变视图修订。插件无法传入路径、URL 或原生句柄。

本机附件由客户端持有。检查时，普通 GUI 连接发送 `media_inspect`，包含轨道类型 `format`、字节数 `bytes` 和可选的发送标志 `upload`。Rust 通过 `media_input` 按偏移索取有限的头部数据，返回同样的 `media_info`。附件关闭后拒绝在途请求。文件路径和原始数据不交给插件，插件预览连接不能调用此操作。

五端使用每个 Flutter 引擎内固定的 `app.ekdys/media/source` 通道，`read` 参数依次为预览标识、偏移和请求长度。每次最多返回一块已认证数据。预览借用附件，关闭时立即撤销该标识并丢弃迟到的响应，其他预览继续使用各自的标识。附件由持有者关闭，最后一个持有者等待在途读取结束后释放数据。跳转后丢弃旧位置的响应。

支持桌面纹理的宿主通过 `app.ekdys/media` 的 `create` 接收本次预览标识、字节长度、认证块大小 `blockBytes` 和音视频轨道类型。Linux 按该块大小配置 GStreamer 的拉取粒度。视频返回 Flutter 纹理标识，纯音频省去纹理。播放器沿用同一套状态、播放、暂停和毫秒定位命令，`dispose` 停止读取并释放解码器、纹理和控制通道。界面在创建过程中关闭时也要释放迟到的播放器。缺少系统解码器时显示预览不可用。 [附件预览](widgets.md)

`ekdys-media` 提供有界的服务端预览，每次生成单张 64×64 帧或至多 0.25 秒的 PCM。它可以服务没有本地解码能力的消费者，但正常文件传输、本地播放和空服务器不依赖此组件。只有服务端本就获得内容访问授权时才可解码；E2EE密文不因需要缩略图或播放而自动向服务端披露密钥或明文。服务端预览、客户端播放和转码分别授权。

有服务端参与时，媒体对象、精确修订、访问授权及撤销以该服务端为权威。客户端解码／播放已经获准交付的内容不转移权威，不能以本地播放器可读取为由访问另一对象、放宽账号／Host权限或绕过服务端撤销；后续新读取仍由服务端批准。当前在线授权无法确认时明确拒绝，不自动改走本地副本或P2P；已交付明文无法被远程收回，离线权利如有需求须另有明确的服务端授权契约。服务器权威也不授予E2EE解密权或客户端OS权限，统一规则见[服务器连接](server-connections.md)。

账号控制消息和插件调用使用已认证的持续连接。媒体读取单独核对服务端、账号、对象、修订和有效期，由 CLI 持有连接并执行取消。当前媒体接口交付有界预览。 [账号会话](accounts.md#持续普通账号连接) · [预览实现](../../../crates/ekdys-media/src/lib.rs)

## 所有权与安装行为

媒体后端由受信Rust宿主控制，放在可选原生组件层，独立于JS加载器、GUI及业务插件；不作为宿主默认依赖，不在空宿主中创建媒体线程或常驻解码进程。多个消费者复用同一组件，分别取得自身操作的授权，不因已安装而获得媒体、文件或网络权限。

普通用户取得对应OS／架构的构建产物，无需自行编译FFmpeg或安装完整多媒体工具集。未安装时正常启动宿主；实际请求媒体功能时明确返回组件不可用与安装说明，不后台下载、不搜索PATH中的任意FFmpeg、不执行下载脚本、不回退到未验证后端。正式安装／更新须复用R-29的独立可信签名、最新选择、撤销、防降级及事务发布；本地摘要校验仅验证候选文件，正式安装与更新仍待验收。

插件只提交受控对象及封闭的解码参数；不能选择可执行程序、任意FFmpeg参数、路径、URL、描述符或进程环境。媒体组件不拥有账号、Host grant、原始文件访问、网络出口或解密密钥。认证与解密必须先由原owner完整完成，交给后端的仅为本次已获准、有界的内存输入；输出为有界像素／PCM，持久化仍走原加密路径，不产生机密明文临时文件。

## 固定基础配置

版本、源地址、摘要与功能白名单的唯一机器可读来源为[构建配置](../../../scripts/build/media_profile.json)。FFmpeg和zlib均固定版本及源码摘要；维护更新须重新核对上游维护／安全公告、签名／摘要、格式和平台证据，不永久冻结首次版本。

| 类别 | 基础范围 |
| --- | --- |
| 图片 | PNG、JPEG |
| 视频解码 | H.264、HEVC、MPEG-4 Part 2、VP8、VP9；H.263为MPEG-4实现依赖，不作为额外产品支持承诺 |
| 音频解码 | AAC、MP3、FLAC、Vorbis、Opus及列明的PCM样本格式 |
| 容器 | 所列流可用的MP4/MOV、Matroska/WebM、WAV、Ogg、FLAC、MP3、ADTS AAC；容器支持不意味着其中任意编码都支持 |
| 输出 | 原始像素及PCM；rawvideo、pcm_s16le输出编码器只服务解码交付 |
| 裁剪 | 无联网协议、任意文件路径协议、设备采集、ffplay、ffprobe、字幕栈及通用压缩编码器；保留CPU汇编加速 |

仅启用`fd`和`pipe`协议，供受信宿主的匿名句柄通道使用。禁用网络／file协议减少可达功能，**不等于OS沙箱**；解码器仍为原生代码，正式消费不可信媒体前必须完成适用平台的实际隔离和硬资源边界。未列明编码、容器组合、色彩／HDR、特殊档次和损坏文件的支持按实际资格拒绝，不默称“所有格式”。

## 构建及包核对

[离线构建工具](../../../scripts/build/media.py)先有界读取并核对完整源码归档的固定SHA-256，再解释归档。仅接收精确顶层目录下的普通文件和目录，拒绝绝对路径、穿越、链接、重复成员及超预算输入；单个源码压缩归档最多32MiB、展开成员最多30,000、总字节最多256MiB。构建使用显式工具链和新工作目录，不隐式联网、安装系统依赖或覆盖已有产物。

每个目标包包含后端、固定配置、构建配方、许可证和文件摘要。相同输入的归档排序、权限、时间戳及gzip头固定；这只保证打包确定性，二进制逐字节可复现仍须固定完整工具链并独立重复构建验证。包核对必须接收独立可信来源给出的完整压缩包摘要，最多8MiB压缩／16MiB展开、最多16个普通文件，并检查目标、版本、精确成员和逐文件摘要；不执行、不安装。包内自报摘要不能作为外部信任根。

独立构建配方位于`build/`，其`ekdys_tools/`仅包含配方需要的包初始化、进程监督和源码核对模块；导入及资源均从配方自身目录定位，不依赖宿主仓库。成员布局随当前配方统一核对，不提供旧布局回退；来源摘要、解码配置、成员上限及运行准入保持原约束。

构建及完整性通过时仍保留`runtime_admitted:false`。源码发布者签名、二进制摘要、Ekdys正式发布签名、安装事务、操作授权和运行隔离是不同的检查，不能相互替代。第三方许可证及所需对应源码随正式发布履行，不为缩小包体删除许可或来源信息。

## 正式运行入口的关闭条件

正式运行入口须在开始和交付前消费原Host票据及当前授权，传递同一绝对期限，限制输入、尺寸、帧数／音频采样数、输出、并发、CPU与内存；取消、撤权、畸形输入、超限、后端崩溃及清理失败不交付部分结果。执行owner须显式回收直接child和通道，观察退出与清理终态，之后新合法请求能够恢复。不能把现有JS计算worker的规则直接放宽给媒体线程。

Linux先取证实际文件系统／网络／进程隔离、继承FD拒绝及不可自行解除的资源上限；其他平台分别实现适配和取证，缺少必要边界则拒绝该平台不可信媒体执行。跨平台配置和构建成功不表示所有OS、实体512MB NAS、高清播放或持续解码已验收。Linux窄预览、原加密记录及本人账号消费者按下节边界实现；共享对象消费见下节；插件SDK选择器与原Engine受信Rust入口见下节，对外传输／CLI密文接收及独立进程装配已实现，正式安装准入仍待验，其他平台明确拒绝。构建及运行验证只使用仓库中的合成小样本。

## Linux有界预览实现范围

管理员可在公开和加密部署策略中指定 `host.media.decode`。加密策略使用能力编号 10，现有编号 0 到 9 各自对应原权限。实际预览仍需应用处理、记录读取和媒体解码三项当前授权。

本批实现中的Rust预览入口仅接收受信调用方已完整认证的内存对象；新增`host.media.decode`能力不包含文件、网络或安装权限。开始及最终交付消费原Host票据，途中与回收后检查原调用方当前授权／取消，父期限不刷新且单次最多15秒。一次最多64KiB输入、32KiB输出，图片／视频只交付一张64×64 RGBA帧，音频只交付最多0.25秒48kHz单声道s16le。每个宿主进程并发最多一次，无排队或常驻worker。后端及helper由受信安装者显式选择，后端必须匹配独立可信SHA-256和Linux aarch64静态ELF布局；不读取包内自报摘要作为权威，不搜索PATH。

每次请求创建新进程，匿名双向socket传入／收回字节，诊断为独立有界pipe，清空环境／根工作目录。读取媒体前验证真实procfs、精确继承FD、匿名端点及同UID直接父进程，绑定父死亡SIGKILL，回读硬AS128MiB／CPU2秒／NPROC32／NOFILE8／FSIZE0／CORE0。仅允许一次FD3的execveat进入已核对后端，CLOEXEC随之关闭；仅可把标准匿名端点复制为有界FD（最多8个），不能引入普通文件或可执行FD，因而不能再次成功execveat。禁止open／网络／其他exec、进程fork及IPC；仅精确同进程线程clone可用并继承过滤器及硬限额。NPROC按同UID线程合计约束，不能称每操作独立线程配额。根用户不合格；其他平台明确拒绝。该边界独立于原JS worker，不放宽其规则。

正常路径显式回收进程和通道；失败／取消／撤权／超限不交付部分结果。原始诊断可能含输入内容，禁止日志或报告复制；错误仅交付稳定code、stage、OS errno、退出状态及诊断摘要，清理错误同时保留原错误关联。实际已验目标和剩余正式准入仍按进度登记；此窄预览不代表播放器、完整客户端媒体API或正式组件安装已交付。

## 加密记录的受信预览消费者

`ekdys-media`的可选`sqlcipher`构建提供`MediaRuntime::preview_record`，由受信Rust装配显式传入原`Store`、创建它的同一Host及`RecordSelection`。选择器只包含原命名空间内的合法记录ID和非零精确修订，不接收路径、URL、根、可执行程序或解码器参数。存储上下文决定插件，调用者不能替换为另一插件借用其媒体许可。此Rust接口本身不决定账号或网络路由，业务主体／对象ACL仍由调用方在开始及交付前复核；命名空间不是用户ACL。下节定义沿原账号owner接入的本人命名空间消费者，插件精确记录选择器与原Engine入口见下节，账号认证传输与CLI密文接收已接通，独立进程装配见[部署入口](../../development/local-servers.md#独立服务进程的插件媒体装配)。

原Host的`host.media.decode`许可在读取前取得，`Store::begin_read`取得独立`host.storage.read`票据。原`PendingRead::with_record`仅借用经认证的有界记录，保留同一存储owner、票据、记录和独占借用，回调前及结束后核对原Host、grant代次、路径身份和精确修订；结束检查失败销毁回调结果，不交付明文或预览。媒体消费者要求选择修订完全相同，缺失与变化分别报`media_record_missing`／`media_record_revision_conflict`。不复制原始记录，不建明文文件／缓存，也不新增存储连接、权限表或writer。

读取、解码、存储最终检查和交付共用原父期限及从入口起至多15秒的较早绝对期限；媒体票据及调用方当前／取消复核贯穿原隔离解码和最终交付，不因读取完成刷新。输出仍为清零持有的有界单帧RGBA或短PCM。原回收完成后才做存储及授权最终复核，任何失败销毁输出；如解码错误与存储结束错误同时出现，外层保留存储错误的code／record_finish阶段并在prior保留解码错误链，不静默丢弃回收失败。其他OS仍明确拒绝解码，不改变原Linux隔离或正式组件安装资格。

## 本人账号的受限远端预览

2026-11-19，实施前边界由实现者自查；无独立审计。可选server的media构建复用原UserDirectory、普通密码会话、持久尝试预算及独立mTLS用途dev.ekdys.account-media。可信装配独立选择目录、用户、原Host、Store和已核对媒体后端；Store命名空间必须精确等于该已认证稳定用户ID。远端只选择该命名空间内记录ID、非零精确修订和rgba／pcm两种固定预览，不提供账号、命名空间、路径、SQL、可执行程序或解码参数旁路。此首个封闭策略只允许本人命名空间；共享对象与管理员精确政策见末节，插件选择器与受信Rust消费者见下节，不把此策略当作通用ACL。

连接复用原TLS1.3、证书链／主机名／精确证书／CRL及密码挑战绑定；客户端先核对独立用户／部署／运行实例及TLS exporter才释放密码。原连接15秒与父期限取较早者，认证、读取、解码、分段交付及正常TLS结束不刷新；每帧4096B及双向70帧上限不变。先完整认证和隔离解码，再交付单帧RGBA或短PCM；输出分段保存在客户端清零缓冲，完整回执、正常TLS结束及原客户端配置复核全部成功才释放。途中每次交付及最终回执前复核原账号、Host双票据、Store路径和精确记录修订；拒绝或迟到不交付成功结果，不重试。已发送的字节不能被撤回，客户端必须保留原最终检查。

媒体失败只在认证连接内交付有界结构化错误：code、stage、errno、退出状态、诊断摘要、固定helper_code及至多四层prior，最多2048B，不含原始媒体、路径或后端文字。server调用方保留原MediaError链；传输结束／回收失败另按原peer错误返回，不能把已准备像素当成功。CLI沿原Registry及匿名同UID加密本地请求提供server preview-media，秘密和记录选择不进argv／环境／stdout；本地tag2认证密文内的首字节1后为原始像素／PCM，0后为上述错误JSON。该入口不保存明文文件、不新增writer或凭据缓存；server／CLI默认构建不携带媒体后端，其他OS缺隔离明确拒绝。正式公开注册／客户端准入、其他OS隔离及正式组件安装资格继续独立验收；共享对象仅按末节精确授权接入。

协议由`ekdys-peer::account::media`唯一维护。请求为version=1（1B）、profile（1B：0=rgba／1=pcm）、ID字节数（1B）、revision（8B大端）及ID，合计12–75B；ID只接受原Store的普通标识，修订1–i64::MAX。成功首帧为1＋原请求完整字节＋输出字节数u32be；随后按4096B精确分段，最后单字节2。RGBA固定16384B，PCM为不超过24000B的正偶数字节；回显、长度、分段或结束不符均拒绝。失败首帧为0＋严格JSON对象，拒绝重复／未知字段、数组根、非法标识和超预算因果链，不附加媒体结果。

本地tag0密文JSON只含account和preview两个严格对象。account统一包含package、instance、authority、deployment、user、password、chain和key；preview为`{"kind":"record","record":"image:one","revision":"1","profile":"rgba"}`或`{"kind":"plugin","request":"原data封套JSON文本"}`，未知／重复字段、数组根和混合两种选择拒绝。revision为规范十进制字符串，profile只能rgba或pcm。authority仍为独立选择的目录运行实例，package／instance仍由原Registry精确选择服务器，不改写Store或后端。插件结果在本地tag2密文中编码为1＋选择字节数u8＋原媒体Request字节＋完整输出；记录预览保持1＋完整输出。两者的失败均为0＋原错误JSON，正常TLS结束前不交付本地结果。

## 插件选择与原Engine预览

2026-11-19实施前由实现者自查，非独立审计。可选`ekdys-app/media`构建提供受信Rust入口`Engine::preview_media`，复用原Engine持有的已准入Package、Host、Store、请求号及执行器。没有第二个权限owner、Store连接、worker协议或后台任务。普通data分发、P2P和客户端插件不会因SDK存在自动获得此入口；当前消费者是可信Rust装配下的server插件选择器，不是播放器或安装端媒体API。

入口消费原`storage.request`封套（kind=data），要求独立的原`RequestControl::with_commit`当前身份／对象检查；缺失以`request_current_unbound`在求值前拒绝。此低层入口的授权范围是整个已附加Store命名空间：可信装配必须在current中独立验证该主体对其中全部记录的预览资格，命名空间名称本身不授权用户。current不接收插件选出的record，不能把只批准单条记录的gate绑定到本入口并声称已有逐记录ACL；精确共享对象继续沿末节原账号政策消费者验证。原请求号与data／event共用，观察后即消费；原视图、输入修订、动作和512B值限制继续有效，不更新业务状态／视图修订。整个选择、读取、隔离解码及交付共用原控制与从入口起至多1秒的较早期限，不刷新阶段期限；worker仍沿原1秒／VM100ms规则。

原插件选择器接收既有dataVersion=1输入，返回严格JSON对象：`{"mediaVersion":1,"record":"media:synthetic","revision":"1","profile":"rgba"}`。SDK的`media.preview`／`media.parsePreview`维护对应构造与严格解析，文本最多512B；仅允许这四字段，重复／未知／null／数组根拒绝。record沿原Store合法标识1–64B，revision为1..i64::MAX规范十进制字符串，profile只能rgba或pcm。不接受路径、URL、命名空间、其他插件、可执行程序、参数、密钥或自报批准。

媒体声明须optional/self，原AppHandle、StorageRead和MediaDecode分别批准。求值前保留三项原Host票据，求值后、解码途中和交付前复核原票据及同一次当前身份检查。读取和解码复用`MediaRuntime::preview_record`及原独占Store，保留精确修订、完整认证、来源复核和回收；输出仍为原单帧RGBA或短PCM，由可信Rust消费者清零持有，不把像素或原正文塞进插件state／view、日志或普通文件。SDK只产生选择，不获得字节、密钥或权限。

选择非法以`media_plugin_selection_invalid`／plugin_select拒绝；其他错误保持原码，并以plugin_authorize、plugin_select、plugin_deliver定位新增边界。原worker诊断仍由同一次Engine执行观察保存；MediaError保留原媒体结构化错误。最终身份／授权失败与选择或解码失败同时发生时，最终错误保留prior，不丢弃原故障。失败不交付部分输出、不自动重试；旧结果不能借新请求号或批准复活。其他OS仍由原解码器明确返回media_platform_unqualified。

## 插件预览的认证交付

专用用途`dev.ekdys.account-plugin-media`复用原账号密码认证、Registry和mTLS；受信服务端装配固定原Engine及其Store，只允许命名空间精确等于已认证用户的本人路由。必须绑定独立当前权威，插件不选择用户、命名空间、后端或服务地址。共享对象继续使用原精确政策路由，不将单记录授权提升为整个插件命名空间授权。

认证后客户端发送最多4096B的原data JSON封套，原Engine校验动作、请求号及视图修订并执行选择。成功首帧为1＋请求原文SHA256 32B＋原媒体Request字节＋输出长度u32be；摘要绑定原请求，选择与输出继续按同一媒体协议校验，随后复用4096B分块与结束2。失败复用原结构化错误。Engine保留三项调用票据和原Store，在解码后、每块前后及结束前后重新检查当前身份、权限和精确记录修订；总期限仍为原1秒与父期限较早者。CLI只有正常TLS结束及Registry最终检查后才在本地加密通道交付选择和完整输出。

## 错误与定位

所有失败均拒绝交付部分结果。`stage`另以record_select、record_read、record_finish标明受控记录选择／读取／最终复核；账号层另以account_authorize、account_deliver、account_transport标明认证装配、交付复核及传输／目录终态；原阶段区分authorize、validate、admit、select、spawn、channel、isolate、exec、decode、cleanup和deliver；`errno`为OS数值，`exit_status`为Unix原始等待状态（例如SIGSYS为31、SIGKILL为9）。`diagnostic_sha256`仅覆盖实际捕获的有界诊断；`helper_code`只解析固定允许名单，不包含任意后端文字，不作为授权或自动恢复依据。`prior`在清理失败时保留原操作错误链，不能用清理错误抹掉unknown／取消原因。原始媒体／诊断不进入日志。

| 稳定错误码 | 含义与定位动作 |
| --- | --- |
| request_current_unbound / media_plugin_selection_invalid | 插件预览未绑定独立身份／对象current检查，或选择结果违反四字段、512B、记录／修订／profile规则；分别定位plugin_authorize与plugin_select，不猜测目标或重试 |
| account_media_namespace_denied / peer_scope_mismatch | 本人命名空间或独立连接用途不符；核对可信服务端装配及账号选择，不自动改选其他Store |
| peer_media_selection_invalid / peer_media_protocol / peer_media_output_invalid / peer_media_error_invalid | 记录选择、协议／回显／分段、固定输出或错误结构非法；拒绝结果，不重连或容错猜测 |
| server_media_rejected | 原媒体失败已在本地tag2密文交付，CLI非零退出；读取该错误的code／stage／prior定位，不把已交付失败收据当成功 |
| 原Host错误、原调用方取消／账号撤销码 | 检查原声明、当前grant／票据、账号会话和父操作；失败不恢复旧grant |
| media_record_selection_invalid / media_record_missing / media_record_revision_conflict / media_record_result_missing | 选择器ID／修订非法、记录缺失、精确修订不符或内部结果缺失；核对可信选择，不自动改选最新记录或重试 |
| 原storage错误 | record_read／record_finish分别表示原读取或最终来源／修订复核失败；沿原存储生命周期处理，prior保留并发发生的媒体错误 |
| media_input_limit / media_output_limit / media_output_invalid / media_diagnostic_limit | 分别检查64KiB输入、32KiB总输出、固定帧／最多24,000B偶数PCM及8KiB诊断边界；不能提高预算掩盖失败 |
| media_deadline_exceeded / media_busy / media_platform_unqualified | 原父期限或15秒较早者已到、同宿主已有请求、目标尚未取得隔离资格；不排队或隐式回退 |
| media_backend_path / media_worker_path / media_backend_hash / media_worker_arguments / media_worker_profile | 可信部署选择或封闭helper协议非法；只使用独立已核对的安装选择 |
| media_backend_unavailable / media_backend_metadata / media_backend_type / media_backend_read / media_backend_digest / media_backend_target / media_backend_elf / media_backend_dynamic | 文件访问、类型／权限、读失败、独立摘要不符、目标或静态ELF不符；保留文件并核对可信安装元数据，不学习文件自报值 |
| media_channel_create / media_channel_clone / media_channel_flags / media_channel_poll / media_channel_metadata / media_channel_type | 匿名通道创建／设置／等待或helper端点检查失败，结合errno及stage定位 |
| media_inherited_descriptors / media_parent_binding / media_root_forbidden | 继承了额外FD、端点与直接同UID父进程不符／父死亡绑定失败、错误使用root；修复launcher资源与身份 |
| media_isolation_unavailable / media_limits_unavailable / media_filter_unavailable / media_filter_install | 固定过滤器生成、硬限额及回读、dumpable或no_new_privs设置失败；拒绝读取媒体，核对适用内核／部署 |
| media_worker_spawn / media_backend_exec / media_worker_wait / media_backend_failed | helper启动、固定FD执行、退出观察或后端异常，结合允许名单helper_code、errno、退出信号及诊断摘要定位；不能复制原始后端stderr |
| media_input_close / media_input_closed / media_input_write / media_output_read / media_diagnostic_read | 受控输入／输出通道失效；进程仍必须沿原owner回收，失败不交付已收集字节 |
| media_cleanup_signal / media_cleanup_wait / media_cleanup_timeout | 回收信号、退出观察或5秒回收预算失败；检查prior并保留现场，不称请求正常结束 |

## 共享媒体对象的受限远端预览

管理员的精确对象授予／查询／撤销、持久格式及错误由[账号契约](accounts.md#共享媒体对象授权与撤销)唯一维护。`SharedMediaObject::new`仅供可信Rust装配从已准入包、已打开Store和精确Request派生；`AdministratorSession::serve_shared_media_preview`在原管理员current gate内调用与本人预览相同的私有服务流程，不新增协议、网络栈、权限owner或通用RPC。管理员人工授予／撤销复用[原私密终端](accounts.md#共享媒体政策的私密终端)，历史容量通过[显式加密归档换段](accounts.md#共享媒体历史归档与换段)释放，不会启动服务或授予Host能力。

远端仍使用原账号密码、独立media用途和原Request，不能选择共享namespace。可信路由固定对象，原UserDirectory复核该账号最新政策、密码材料、签发管理员和期限；只允许明确`media:`命名空间，不能读取任何`user:`正文。Host仍分别批准StorageRead和MediaDecode，包准入或管理员授予不替代这两项许可。开始、解码、每段交付、结束和最终释放均消费原会话current，借用的管理员gate覆盖同一操作；期间管理员记录替换／权限失效、目录或Store来源变化、撤销、到期及记录修订不符均拒绝旧结果。持久政策时间复用原预算时钟；每次current核对政策时间，同时保留操作最初计算的单调截止，不因重算刷新寿命。正常流程显式logout、Store关闭及进程回收沿原owner处理。

客户端和CLI继续复用原preview-media协议／密文收据，无需新增模式或携带授权摘要；服务端部署选择本人路由或共享路由。Rust装配及真实账号／TLS／SQLCipher／隔离解码消费者、人工授权终端和显式历史归档均已接通；远端媒体预览仍缺少公开管理员监听和长期服务监督。客户端[内置附件播放](#界面呈现与服务端预览)由各端系统适配器提供。管理员会话必须由可信部署装配独立选定；不能从媒体请求或待验目录自动登录管理员。外部签发、唯一激活／全局撤销及全盘防回滚资格保留。
