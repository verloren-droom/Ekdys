# 独立执行进程契约

请求和响应采用版本 1。模式字段区分单次执行与交互调用。父端管理请求、期限、取消和直接子进程回收，worker 执行插件脚本并返回受限结果。 [设计决策](../../decisions/0007-worker-process.md) · [验证记录](../../development/m1/worker.md)

父端在执行目标入口前设置工作目录，worker 在读取请求前安装并复核资源限制。公开请求的入队、最终提交和取消由宿主处理。 [公开请求寿命与取消](events.md#公开请求寿命与取消) · [启动边界验证](../../development/history/host.md#m3-worker启动边界收紧)

## 范围与信任

当前实现精确准入第一方逐调用执行，使用合成输入取证。macOS ARM64已有本机参考，Linux aarch64-musl已有独立内核计算边界验证；具体组合见[平台矩阵](../../clients/platforms.md)。每次调用启动独立`ekdys-worker` Cargo包的同名可执行文件，执行结束后释放；宿主CLI不兼任worker入口。不建常驻池、网络监听、业务存储或不可信插件入口。其他组合分别待验，非Unix明确不可用。

Host、调用票据、批准记录和最终 action 提交留在宿主。worker 只接收有界源码与 JSON 输入，返回计算结果；不能批准权限、调用宿主能力或以返回字段自证授权。宿主取得票据后才执行，收到结果后仍验证 action 字段、能力及票据的当前有效性。

无跨调用状态只描述 worker/VM，Host 自身保留内存控制状态。本契约不提供长连接、异步订阅或可恢复会话；后续长时业务的状态和资源约束见 [核心设计](../../architecture/core-design.md#状态归属与长时执行)。当前吞吐/极限测量见 [性能基线](../../development/m1/performance.md)，实际插件容量按各自工作负载测量。

独立地址空间用于故障分离与宿主独立终止。默认worker以当前非root OS用户运行；Linux必须安装[计算系统调用边界](#linux计算进程的系统调用隔离)，macOS普通构建不提供OS文件／网络沙箱，显式打包目标按[App Sandbox契约](#macos-app-sandbox打包目标)取得有限证据。进程RSS硬配额、发布者身份认证及全平台完整隔离尚未取得。JS不提供派生进程API；Linux另从内核拒绝派生／执行，其他目标及更高信任风险须有对应隔离和回收证据。

## 启动入口与安装布局

专用入口不接受命令行参数，只接入原有 worker 请求、资源限制和 VM 模块，不接入本地宿主 CLI、包批准或业务提交入口。Unix 入口在检查参数和读取请求前先禁用并核验 core 转储；失败以静态 `process_core_dump_unavailable` 和退出1拒绝。随后由受信入口将自身工作目录设为`/`，失败以`worker_directory_unavailable`和退出1拒绝，再检查参数及读取请求。多余参数以 `worker_arguments_invalid` 和退出1拒绝，不读取请求或执行源码。参数合法后、读请求前的资源限制初始化失败保留退出78；其他入口或传输失败退出1。合法 Runtime 错误仍作为原响应帧返回，完整写出、刷新并显式半关闭响应方向成功后退出0，不能用进程退出成功推断脚本或业务成功。

本地宿主 CLI 以 `current_exe()` 的父目录定位 `ekdys-worker` 加目标平台 `EXE_SUFFIX`，不搜索 PATH、环境变量或调用工作目录，不回退执行宿主本身。无法取得宿主位置或父目录返回 `worker_executable_unavailable`；已确定目标不存在或不可执行时沿原执行器返回 `worker_spawn`。部署和迁移必须将两个受信可执行文件放在同一目录，并保护文件及所在目录不被非授权替换；包目录仍由操作者显式提供。服务端宿主仍由操作者显式传入 `WORKER_EXECUTABLE`，由其受信入口一次固定为绝对路径；两种调用方均不追加 worker 参数。

固定安装关系和二进制名称只确定启动目标，不认证文件身份、发布来源或权限，也不阻止符号链接或后续替换。授权票据和最终提交继续由父 Host 负责；父端1秒总期限、VM100ms及既有堆、栈、帧和进程资源预算不变。实际执行资格及未归因的间歇期限失败统一见[进度](../../development/progress.md)；候选体积和短样本不能替代完整回归、性能或平台验收。

执行器只接收窄`WorkerCommand`：受信调用方提供绝对可执行文件路径及显式非秘密参数，执行器拒绝相对路径；`WorkerCommand`不提供环境、工作目录、stdio、启动钩子或任意`Command`转换入口。参数只服务于受信替代worker／测试目标，生产专用worker仍无参数。环境、通道、平台启动及直接child监督由执行器拥有，Host的开始／最终授权和业务提交不转交给命令对象。

macOS的专用`ekdys-worker`只保留实际使用的动态依赖，链接时关闭主程序的无用符号导出；不向原生插件提供C ABI，也不启用动态模块加载器。配置仅作用于该二进制，不改变服务端、共享库或其他平台的链接选项。此裁剪减少镜像冗余，不保证冷启动上限或混合业务尾延迟。

## macOS App Sandbox打包目标

本机第一方的额外受限目标由`python3 -m scripts.build.worker_macos --worker WORKER --output NEW_APP.app`显式创建，不修改原可执行文件、不自动重建或替换现有部署。输入为受信构建的现有专用worker；输出目录须不存在。工具只复制专用worker及固定Info.plist，用本机ad-hoc签名、Hardened Runtime和唯一`app-sandbox=true` entitlement封装，再严格核对签名、identifier及完整entitlement集合；错误保留未完成候选并拒绝成功，不自动清理或回退。工具不启动worker、不配置开发者身份/profile、系统信任或Keychain。ad-hoc只用于本机参考产物，不是发布者认证、公证或分发资格。

服务端原显式`WORKER_EXECUTABLE`可以选择生成的`NEW_APP.app/Contents/MacOS/ekdys-worker`。逐调用仍走同一执行器、新进程／新VM、空环境、默认拒绝额外FD和原期限／回收，不经`open`、LaunchServices或常驻代理。此目标只在受信打包、实际签名和目标OS拒绝证据相符时登记对应子项；目录／名字及签名检查不替代系统policy取证，完整权限、原负载性能及目标部署须分别通过，当前失败按进度保留。安装方保护整个bundle及其父目录；当前执行器不认证指定路径的签名或阻止同用户替换，不能将任意同名worker当作受限产物。普通CLI同目录布局保持原契约，尚不自动选择bundle。

此目标不给网络、用户选择文件、设备、调试、动态代码或继承沙箱权限；QuickJS继续使用解释执行及原VM预算。App Sandbox的系统允许资源和自身`com.ekdys.worker`容器仍可能可访问；`FSIZE=0`也不禁止空文件、目录、删除或文件名侧信道，因此不得在其中保存正文、密钥或业务状态。应用持久数据仍只经原受控加密Store，包内签名资源不等于受保护的秘密。多个插件／主体不得据此共享原生机密状态或取得第三方开放资格；IPC、系统服务代理、整进程RSS与目标部署保管继续单独验收。

权限范围按[统一基线](../../security/sandbox.md#必须纳入的权限基线)执行，包含跨进程控制、IPC／系统代理、容器残留、代码／环境／句柄、设备／凭据及整进程资源。执行器只拥有所属child及匿名通道，签名工具只拥有新候选，worker只收紧自身限制；增加基线不授予任一owner申请OS权限、修改系统账号、扫描个人数据或清理共享容器的权力。没有实际拒绝或配额证据的目标继续保留待验，不能将“未配置额外entitlement”解释为所有系统能力已被禁止。

## worker 进程资源限制

按目标部署验证派生进程限制及 macOS 签名装配。 [实现与验证范围](../../development/progress.md)

worker读请求前复用[启动身份规则](#本地通道与帧)，拒绝root主身份及真实／有效UID或主GID不一致的环境，沿原`worker_limits_unavailable`／退出78拒绝；合格身份仅降低自身继承的`RLIMIT_NPROC`软／硬上限至0并回读，禁止在该身份下继续派生进程。它是当前worker自身持有的per-process限额，不改变父进程或同用户其他进程的限额，不是全用户配额管理员。不能限制进入受信Rust入口前的加载器，也不允许以此宣称系统服务代理、IPC或root攻击者被隔离；实际平台拒绝证据分别取证。

资源限制的适用范围及实际拒绝结果见[资源限制记录](../../development/m1/worker.md#worker-进程资源限制)。

专用worker在读取请求头、正文或解析JSON之前，仅对自身依次收紧Unix进程限制：core转储最大0字节、普通文件最大0字节、打开描述符上限32、CPU时间上限2秒、派生进程上限0。每项新hard为继承hard与目标上限的较小值，新soft为继承soft与新hard的较小值；设置后立即回读并要求与目标soft／hard完全相同。保留更严继承限制，不尝试提权或恢复较宽上限。任一读取、设置或回读不符即拒绝读取请求、创建VM及执行源码，部分设置成功也不继续执行；非Unix明确不可用。该阶段仍核对core限制，不因入口已先禁用而移除；限制入口私有，不在宿主、通用runtime或插件API中提供设置能力。限额从请求读取起覆盖工作负载，未覆盖加载器及Rust入口前的执行；CPU硬限额仍为2秒，不延长父端期限。

限制初始化失败时，直接worker入口仅以保留退出码78结束，不向尚未确认安全的stderr写诊断；父执行器将该退出码映射为独立LimitsUnavailable并沿原CallError/ServerError传递静态`worker_limits_unavailable`，不塞入VM RuntimeError或允许任意错误字符串。本地宿主CLI传播同一错误时也保留退出78，其他CLI错误仍沿原退出状态。父端仍关闭通道并回收该直接child，清理/取消/总期限的原错误优先级保持。保留码只解释受信worker的失败，不构成身份、来源或授权证明；其他异常退出仍为worker_exited。正常结果协议及版本不变。

CPU上限是进程CPU时间，不能当两秒墙钟或一组后代的总配额；原父端1秒及VM100ms仍各自生效。文件限额本身不覆盖目录操作、已有文件读取或socket，描述符限额不关闭已继承句柄；Linux另外通过固定系统调用边界拒绝这些访问，并设置整进程地址空间硬上限，不能将其写成物理RSS配额。其他目标的整进程内存限制另验。专用worker的受信通道为匿名socket/stdout及丢弃stderr；Linux与macOS在读取请求前拒绝不符的标准端点，其他Unix不因此取得同项入口核验资格。普通文件重定向不属于支持用法，0字节文件限制也不能代替端点校验。各平台实际证据由[平台矩阵](../../clients/platforms.md)维护。

## 本地通道与帧

macOS专用worker在读取请求前核验标准通道：stdin／stdout必须是同一匿名AF_UNIX stream端点，内核报告的peer PID／UID／主GID须与当前直接父进程及worker身份相符，stderr必须是系统`/dev/null`字符设备。父PID在核验结束时再次确认；不符或检查不可用按`worker_limits_unavailable`／退出78拒绝，不读取请求、不创建VM，也不向被拒绝的端点写诊断。此项防止错误重定向或转交通道被当作所属执行器通道，不认证任意父进程的软件身份，不授予宿主能力，也不代替macOS完整IPC、宿主死亡绑定或系统沙箱。

macOS随后经系统`/dev/fd`核对实际继承描述符：目录必须来自devfs，只允许0／1／2及检查时临时打开的目录FD；额外FD、缺项、枚举失败或超过六个目录项立即拒绝。该枚举包含高于已收紧NOFILE限额的仍打开FD，不扫描数值区间、不读取句柄内容、不关闭其他owner的句柄。目录在读请求前释放；检查依赖受信系统的devfs路径及入口尚未创建线程／运行插件，不提供任意路径选项，也不宣称加载前隔离。

Unix执行器在创建worker通道前核对一次真实／有效UID及主GID：两种UID均须非0且相等，两种GID均须非0且相等；否则按`worker_limits_unavailable`拒绝，不创建child，不主动切换身份。专用worker在读请求前调用同一身份规则再次核对实际执行身份，拒绝使用setuid／setgid产生的上述身份差异。该规则不检查saved ID、补充组、Linux capabilities或任意原生代码后续行为，受信部署仍须禁止特权文件／权限配置；不能将身份相等当作最小权限或完整沙箱资格。

每次直接worker在执行目标入口之前建立自己的进程组，PGID为该新child的PID。macOS及Linux GNU／musl用`posix_spawnattr_setpgroup(0)`及`POSIX_SPAWN_SETPGROUP`，其他Unix用安全的`Command::process_group(0)`；准备／启动失败沿原错误拒绝，无继承宿主组的回退。不修改父进程组，不创建额外进程或线程。此边界隔离默认面向本组的信号，不阻止同UID定向信号、显式选择其他组、session／控制终端访问或其他跨进程操作，不构成进程树／IPC沙箱。父端仍只控制并回收其直接child，不因为分组而对负PID或任意后代发送信号；原取消、期限、EOF、成功退出及最终授权条件保持。

使用继承的 `AF_UNIX` socket pair，无命名地址、文件路径或 TCP 端口。父端非阻塞读写；子端分别作为 stdin/stdout，stderr 丢弃，启动环境为空。macOS及Linux GNU／musl适配以`posix_spawn`启动绝对路径，并用各自libc的`posix_spawn_file_actions_addchdir_np`在exec前把child的工作目录设为`/`；准备或执行该action失败均拒绝启动，不回退到继承目录。该变化不修改父进程目录，不开放调用方自选目录或启动钩子。加载器及Rust运行时因此从`/`启动，受信入口禁用core之后仍再次设置`/`，保护直接调用入口的现有语义。其他Unix适配继续由标准`Command`在启动时设置`/`，受信入口仍核对自身切换结果。空环境及工作目录约束不消除OS用户身份、动态库或失陷本机风险。通道不是TLS，也不承载网络或持久化；独立[服务端宿主](event-sessions.md)的TLS由其传输适配管理。

macOS的spawn属性显式启用Darwin的`POSIX_SPAWN_CLOEXEC_DEFAULT`，默认关闭未由file actions指定的继承描述符；只把同一子通道映射到0／1、`/dev/null`映射到2。准备阶段在共享边界内完成socket／文件创建及close-on-exec设置，描述符已大于2时直接保留原owner；仅当创建占用0／1／2时，才用原子close-on-exec复制移到大于2的句柄，并在返回前关闭低位原件。父端及全部file-action来源均再次核对大于2，防止标准描述符缺失时互相覆盖或改变父端stdio槽位；file actions完成dup后显式关闭子端与null来源，只保留预期0／1／2。信号mask设为空，SIGPIPE恢复默认。属性、file-action准备或spawn失败均明确返回原启动失败，不回退到较弱继承模式；其正错误码处理依赖[本地nix补丁](../../development/technology-policy.md#本地nix启动补丁)。exec后FD检查只能验证已执行目标可观察的描述符，不能证明spawn内核中间过程没有临时端点引用，也不能单独解释启动耗时。Linux GNU／musl使用相同的POSIX属性、明确stdio映射及来源关闭，但不设置Darwin专用默认关闭标志；它仍以独占launch协调阻止参与的非原子描述符准备窗口与实际spawn并行。其他Unix仍用标准`Command`；这些目标不承诺关闭全部非标准描述符，调用方继续管理额外句柄的继承标志。历史macOS的Command继承对照保持原证据身份，不能当作当前适配结果；文件／网络隔离及不可信代码资格仍须分别验证。

参与本仓库生产适配的描述符准备和标准子进程启动共用执行器的进程内准入边界。`with_descriptor_setup`允许多个描述符准备操作并行：macOS worker的通道创建、复制及收紧，以及网络listener／accept、连接出站通知和后台owner退出通知的非原子socket创建，须在返回前完成各自close-on-exec设置及适用核验。macOS当前Rust的socket pair、TCP bind和accept在创建后另设close-on-exec，不能与可能继承这些中间描述符的标准spawn并行；provider、系统凭据子进程及未使用POSIX适配的Unix worker通过`with_launch`独占准入，覆盖原通道准备、标准spawn及临时子端／Command释放。Linux GNU／musl的准备与独占区间按下述两阶段规则执行。macOS worker在共享准备结束后释放准入，随后的属性／file-action准备和`posix_spawn`在边界外执行，依靠上述默认关闭策略拒绝额外FD继承。执行、通信、认证、Store、等待退出及回收始终在边界外，资源所有权仍由原owner持有。原子close-on-exec文件打开及描述符复制本身不要求扩大边界。

Linux GNU／musl的worker先在共享描述符准备边界内完成本次socket／null的创建、close-on-exec和标准槽位避让，离开共享边界后构造原固定属性与file actions；只有复核原取消／绝对期限、实际POSIX spawn及安装唯一child owner、释放临时子端占用独占launch准入。准备与spawn两个边界不嵌套，任何等待均计入同一原期限；属性／action／spawn错误不回退到Command或较弱stdio。macOS继续在默认拒绝继承保护下于launch边界外spawn。

准入计数、等待中的独占启动和中毒状态由一个私有Mutex保护；条件变量与同一状态锁配合，只在准入条件可能放开或必须传播中毒状态时通知等待者。共享准备只在最后一个reader释放且已有等待writer时通知；最后一个等待writer撤回且没有活动writer时通知reader，活动writer释放仍通知。中毒始终广播，即使还有其他reader；通知条件与状态更新在同一锁内判断，解锁后通知，不新增等待者计数或复制状态。等待中的独占启动阻止新共享准备插队；等待者复查同一谓词，通知不等于取得准入，检查回调、OS准备及spawn均不在状态锁内执行。单次条件等待最多为原剩余期限与1ms的较小值，唤醒后继续按原规则复核取消和期限，不刷新预算。任一模式的回调展开先标记边界中毒、再释放和通知，之后明确拒绝；错误返回正常释放。该协调不拥有child、通信或回收，也不提供OS硬实时启动保证。

独占启动在等待前登记原子writer意图计数；共享准备在取read前后复核该计数，观察到待启动writer即让出，防止连续新准备操作挤占独占启动。意图登记由RAII守卫归还，取消、期限、错误及panic展开均不得遗留计数。争用时按原取消／停止和绝对期限检查，每次休眠不超过原剩余期限与1ms的较小值；无请求期限的listener／owner通知创建仍观察原停机标志。read或write模式中的边界回调panic均将该进程内边界标为不可用；该标记或锁中毒沿各owner原静态错误拒绝，不恢复锁内状态。此边界不得嵌套，不刷新期限，也不能中断已经进入的OS spawn；它只协调参与的调用，不能替代任意原生代码的继承句柄允许名单或OS沙箱。继承窗口是否关闭须由对应适配的真实回归确认，不能据局部机制或后续通过关闭历史初始化及性能问题；此前启动前窗口的累计耗时也不能全归因为该协调锁。

交互回复在发送端校验一次；Unix 监督器借用回复正文，以分散写入传送长度、标记和正文，并处理短写。接收端独立验证 UTF-8 和有界 JSON，沿同一块内存移交正文，在规定的 EOF 前继续持有清理责任。

非交互调用的每个方向传送一个 JSON 帧。4 字节大端无符号长度仅计入 UTF-8 JSON 正文。首次请求的 JSON 最多 8 MiB；有资源时，随后另传清单声明的原始资源，合计最多 8 MiB，之后到达 EOF。响应 JSON 最多 1 MiB；先核验声明长度再分配，拒绝截断、超大声明、非法 UTF-8/JSON、未知/重复字段或尾随字节/额外帧。帧上限包含 JSON 字符串的转义开销。

专用Unix worker的`worker::run`先由通用`write_response`完整写入响应帧并flush，成功后再以既有nix安全封装对stdout socket执行`shutdown(Write)`，显式结束响应方向，使同一端点的其他描述符引用不再延迟该方向的EOF。半关闭失败返回静态`worker_transport`并以非成功状态退出，`ENOTSOCK`也不忽略；该入口要求专用socket协议，不取得普通文件或管道stdout的支持资格。通用`write_response`只负责帧写入及刷新，不负责关闭任意writer。显式半关闭不改变帧格式，也不使EOF代替完整合法响应、成功直接child退出和回收。

普通 JS 调用的最小请求如下。

```json
{"protocolVersion":1,"mode":"call","source":"globalThis.handle = x => x;","input":"null"}
```

`protocolVersion`固定为整数1；必需的`mode`为`call`或`interactive`，分别选择同步单次调用及显式P2P交互，见本文末节。缺失／未知模式或其他版本均拒绝。source/input均为字符串；源码上限 1 MiB UTF-8 字节，input 仍按核心 64 KiB/深度 32/安全数值/Unicode/无重复键规则验证。宿主从已核验清单取得入口。JS 请求默认省略 `entry`（等同 `"entry":"plugin.js"`），Lua 请求携带 `"entry":"plugin.lua"`。显式 null、其他值和路径均拒绝。受信 worker 按构建时启用的后端执行；缺少对应后端时，同步和交互两种模式均先返回 `runtime_backend_unavailable`，不发起对端交换。插件无法通过请求更改 worker 的固定 VM 预算。

当所选快照有资源时，首次请求还含原清单的 `resources` 数组，随后发送同一快照的最多 8 MiB 原始资源字节。宿主从已校验的包取得描述和字节，worker 在分配前核验描述及长度。插件只能按逻辑名称读取本次调用的资源，无法选择包、宿主路径或 URL。二进制返回 VM 内的副本，文本使用严格 UTF-8，缺失返回 `null`。资源读取沿同一调用、VM 内存及时间预算。

入站请求、响应和非null的worker阶段报告必须是JSON对象，拒绝位置数组及其他根类型；成员次序可变，缺失、重复及未知字段仍拒绝。该约束在流式反序列化入口执行，不先转成通用JSON值，不改变input／成功data内部可包含数组的核心JSON语义、线格式或版本。

仅检查input／成功data是否合法的入口复用core的严格JSON校验，需要读取内容的消费者继续使用`parse_json`。两者共用同一visitor及64KiB／深度32／安全数字／Unicode／重复键／完整输入结束规则；纯校验不构造值树，只为尚未结束的对象保留重复键索引。各进程／网络／文件信任边界仍独立校验，不从父端、worker或SDK继承“已验证”权威；字节预算、取消／期限、最终授权和错误优先级不变。

同一worker进程内，`read_request`在完整帧、EOF、版本及源码预算检查后，将input移入core的不可变`JsonText`；构造先接管清理责任，再完成原完整校验。`evaluate_validated`借用其`JsonTextRef`，复核本次VM预算、源码／输入字节及期限后创建新VM，不重复遍历相同不可变文本。直接接收原始文本的`evaluate`仍完整校验；两入口共享同一执行实现。VM输出先核对精确UTF-8长度、完整JSON及期限，再复制为自有`JsonText`，通过原pending-job／最终期限检查后移交`Response::from_json`，不再进行第二次相同输出遍历。原始文本的`Response::success`仍先完整校验，失败、取消和正常展开均沿所属owner清理。

`JsonText`／`JsonTextRef`不提供可变访问、未校验构造或反序列化入口，只传递本进程内不可变字节的格式不变量；不是授权、来源或沙盒资格。将其序列化后，接收方仍从原始字节验证。父执行器的私有`WireResponse`及Engine动作校验保持独立，EOF、成功退出、真实回收和最终授权仍是交付前提。

响应精确为：

```json
{"protocolVersion":1,"kind":"ok","data":"null","worker":null}
```

`worker`为必填字段：受信替代执行器可显式为null，专用worker返回下述固定阶段对象；缺字段、未知/重复字段、非u64或逆序时点均拒绝。kind 仅字符串 `ok` 或 `error`。ok 的 data 为不超过 64 KiB 且通过核心校验的 JSON 文本；error 的 data 仅允许 `RuntimeError::code()` 对应的静态原因码，未知码拒绝。worker 不输出日志、源码、异常正文、Host 对象或票据。worker 的正常协议化执行错误不等于进程崩溃。

VM在同一次原生序列化中提前拒绝字节下界已确定超限的输出；完整结果仍按精确UTF-8和核心JSON大小／深度规则复核。下界、包装对象及getter语义由[同步脚本与结果](plugin-host.md#同步脚本与结果)统一定义。结果复制到Rust后，由runtime局部清零owner持有，覆盖上下文内／外最终期限及pending-job复核；任一拒绝或展开均清零该Rust缓冲，全部通过才无复制转移给调用方。执行器的响应校验、显式回收及最终控制检查继续拥有各自结果寿命。本措施不覆盖QuickJS堆、Serde内部scratch、系统副本或已交付结果，也不构成整进程无残留保证。

## Linux计算进程的系统调用隔离

此适配仅属于Linux worker，不进入core、SDK或GUI。实现与实际运行资格分别登记在[进度](../../development/progress.md)，不由本文的规则描述推导平台通过。macOS按App Sandbox的实际证据限定，Windows及其他系统须有各自机制；Linux规则及验证不外推为全平台隔离。

Linux的aarch64、x86_64及riscv64计算worker在读取请求及创建VM之前，先收紧并回读至多64MiB的整进程虚拟地址空间软／硬上限、关闭并回读dumpable，再经固定版本seccompiler将不可由插件修改的BPF过滤器同步安装到全部线程。既有CPU、FD、派生进程、文件增长、core及VM限额继续执行；没有创建额外执行进程或复用VM。过滤安装／线程同步／no_new_privs核验失败及未支持的Linux架构明确返回worker_limits_unavailable，不降级执行。

Linux计算适配在安装过滤之前，将本次worker绑定到实际创建它的宿主线程寿命。stdin须为无路径／abstract地址的AF_UNIX stream socketpair，内核SO_PEERCRED的PID、UID及主GID须与仍存活的直接父进程及当前worker身份一致；该信息是通道创建时的快照，不是官方程序证明。先取得并核对父PID，再设置并回读PR_SET_PDEATHSIG为SIGKILL，最后重新核对父PID；任一失败、父已变更或转交了由其他进程创建的通道均沿worker_limits_unavailable拒绝，不读取请求或创建VM。过滤不允许清除该信号、切换身份或再次exec。父线程在绑定后退出时由内核终止worker；父在绑定前消失时由第二次身份检查拒绝，不依赖通道EOF、VM或CPU限额迟后结束。

同一Linux适配在绑定父线程后、读取请求及安装过滤前，核对标准描述符及本进程的实际打开描述符。对0／1／2各执行一次fstat：stdin及stdout须为同一socket对象，类型均为socket、设备及inode相同；stdin继续独立满足前述匿名stream及父身份检查。stderr须为Linux的null字符设备（设备号1:3），不能转为普通文件、管道、其他socket或其他设备。此检查不打开或解析这些FD的路径，也不从FD编号或同一对端身份推导通道相同。

受信部署须挂载真实procfs；以CLOEXEC、DIRECTORY打开固定`/proc/self/fd`并经fstatfs确认procfs，只容许0／1／2及该次检查独占的目录FD。标准端点不符、缺少标准FD、额外FD（包括超过收紧后NOFILE上限的旧FD）、读取失败或非procfs均沿worker_limits_unavailable／退出78拒绝，不读取输入或创建VM；该失败只通过退出码交付，不向尚未确认安全的stderr写诊断。失败退出释放继承资源。目录检查只遍历一次至多六个预期目录项，发现异常立即拒绝，不扫描NOFILE数字范围、不解析链接目标或打开所指文件；目录owner在过滤安装前销毁。此时入口尚未运行插件、创建线程或打开其他应用资源，过滤随后禁止新线程及额外资源。现有父启动路径仍负责CLOEXEC及明确stdio；此检查不替代exec前的默认拒绝继承，不修正加载器已发生的行为，不支持伪造proc挂载的恶意部署，也不宣称其他Unix具备相同入口检查。

这项Linux机制不增加监控线程、定时轮询或新通道，也不发送进程组信号。Linux的parent-death语义绑定创建线程：即使宿主进程仍有其他线程，创建线程结束也会终止所属worker，调用方必须让该线程覆盖同步调用寿命。它不限制宿主仍活着时的全局停止，不回收宿主被强杀后已终止child的僵尸；后者由宿主系统的init／subreaper承担。不自动设置生产宿主subreaper，不形成任意进程树监管，也不覆盖设置前的加载器或同UID恶意部署；其他OS须以各自目标机制及实际证据判断，不能从Linux推导宿主崩溃回收资格。

规则默认终止进程，仅允许原协议stdin读取、stdout／静态stderr写入及stdout的写半关闭，以及计算所需的私有匿名非执行内存、私有futex、单调／墙钟、有限随机和退出操作。禁止新文件／目录及元数据修改、套接字／监听／连接、命名IPC／共享内存、文件映射、派生／执行／新线程、信号／调试／跨进程内存、命名空间／挂载、权限变更及修改已安装的限制。标准FD及相关参数按完整64位比较。`mmap` 的匿名占位描述符允许 `-1` 的符号扩展和零扩展两种形式，仍要求私有、匿名且不可执行。`mprotect` 无法添加执行权限，过滤安装后无法读取其他继承FD。完整名单由worker的私有Linux适配独占，SDK和manifest没有追加例外的入口。

这是exec及动态加载之后、请求读取之前的计算边界；不约束加载器在安装前的系统行为，部署仍须保护worker及其依赖。64MiB限制的是地址空间，不等于物理RSS上限或长期无泄漏证明；系统调用过滤也不消除内核漏洞、微架构／计时侧信道或同UID外部攻击者。父执行器仍独占直接child、原期限／取消及回收，进程被规则终止必须拒绝结果，经新调用验证恢复，不把EOF或部分响应当作成功。

## 截止、取消与回收

Unix执行器只有一个直接child状态owner，按精确PID等待并缓存正常退出／信号退出终态。标准Command取得的child只转移一次回收权，macOS及Linux GNU／musl的posix_spawn结果也进入同一owner；标准句柄不再平行保留等待／信号状态。等待被EINTR打断时重新观察同一child；等待返回ECHILD即永久失去所有权，后续wait／kill均拒绝，不再对该数字PID发信号。该拒绝不能冒充成功退出或清理完成。

正常清理先关闭所属通道，再等待直接child；任何等待错误均不进入kill分支。ECHILD报告worker_cleanup_failed并释放失效owner，其他等待错误保留owner供正常展开尽力重查，但不在失败观察后盲目发信号。只在已确认仍由本次owner持有且尚未退出时终止，随后精确等待并回收。外部代码须遵守唯一回收者契约，不用waitpid(-1)、SIGCHLD自动回收或另一线程抢占child；此状态保护不等于pidfd，也不能消除任意外部回收者在检查与信号之间制造的PID复用竞态。

1. 父端编码/校验、启动、传输、等待与接收均处于一次宿主调用的总期限内；启动前建立单调时钟期限，零期限或时间溢出拒绝。CLI 验证总期限 1 秒，VM 仍使用原 100 ms、堆 8 MiB、栈 256 KiB 上限；两者都是防失控上限，不是产品延迟目标。QuickJS 在初始化、准备执行源码、输入解析、处理器与 Promise 完成、输出转换之间复核同一 VM 期限，逾期即结束本次调用。原生操作跨过期限后，该操作返回时同样复核。
2. 执行器只借用受信Rust调用方提供的`&dyn CancellationSignal`，通过`is_cancelled()`观察停止条件，不拥有会话、授权或取消发布权。调用方可用借用闭包组合既有关闭／停机标志及单调期限，无需为每次主应用调用新建`Arc`或监测线程；观察器不得借此扩大授权。仍需独立发布取消的扩展InFlight保留原可克隆`Cancellation`句柄，取消单调且不可重置，同样实现该只读接口，不向JS暴露。开始前已取消则不启动；运行期间每轮检查取消和期限，接受结果前再次检查。取消／超时赢得最终检查则不接受结果，不能撤回已提交副作用。
3. 父端在同一线程有界推进读写、检查子进程状态和截止时间。无进展且响应未到EOF时，使用socket就绪等待，只有请求尚未写完才监听可写；HUP/ERR仅提示返回原读写/退出检查，不代替真实EOF或成功退出。每次请求的等待不超过剩余期限与1ms的较小值；Linux使用纳秒ppoll，包含最后不足1ms的余量，响应就绪可以提前返回。macOS／iOS／FreeBSD／DragonFly／NetBSD／OpenBSD复用本次kqueue同时等待socket及所属child退出，kevent使用纳秒期限；剩余不足1ms时仍可被响应唤醒。没有上述适配的Unix才保留毫秒poll及不足1ms的有限睡眠。具备退出通知的目标在响应EOF后等待退出事件；其他目标在EOF后有限睡眠，避免持续HUP忙等。中断返回外循环复核控制；实际唤醒仍受OS调度影响。没有读写后台线程及无限 join。写完请求关闭写半部，worker 核验请求 EOF 后才执行。
4. 只有完整合法响应、EOF、成功直接child退出、该child回收及最终取消/期限检查均通过才可接受结果。进程异常、协议错误、取消和超时明确拒绝，静态错误不回显数据。
5. 每次调用独占直接child与通道。macOS及Linux GNU／musl在`posix_spawn`成功取得PID后、任何可失败操作或外部回调之前，立即安装唯一私有child owner；其他Unix在Command成功返回后将直接child转入同一owner。该owner缓存已观察的终态，后续wait／try_wait复用它，不再次回收或对已回收PID发送信号；wait观察到`ECHILD`后清除PID所有权，后续kill／wait明确失败，不能把数值PID当作仍有权控制的进程。所有终态关闭通道，必要时终止仍拥有的直接子进程并wait回收；显式清理失败须返回错误，析构路径仍兜底尝试。不能只发送kill就宣称已回收，也不能把前次响应或通道带入下一次执行。server对`worker_cleanup_failed`沿[Engine终止故障](events.md#宿主授权锁定与明确恢复)停止当前组装实例，不自动开始下一调用。
6. OS 启动、调度和不可中断内核状态可能超过观察间隔；机制不是硬实时，也不能保证操作系统层面的绝对回收时限。借用观察器或独立取消句柄不代表已实现完整并发管理服务或CLI实时权限中心。

公开请求的原一秒绝对期限在进入actor邮箱之前建立，包含排队，不在出队或启动worker时刷新；执行器自己的单次总期限仍为一秒，VM仍为100ms。前者通过原取消检查协作终止执行，后两者继续分别限制执行器及脚本，不能将任一预算理解为全部内核操作和清理的硬时限。

Linux适配在取得直接child后、写请求前打开内核pidfd（要求Linux5.3及以上），用同一退出就绪接口在响应EOF后等待原child退出，替代定时睡眠轮询。pidfd只负责唤醒；退出码、回收和失权仍由原Child的waitpid维护，通知不代表成功。描述符由内核原子设置close-on-exec，随本次交换释放；已回收child无需创建，创建／等待失败明确拒绝并沿原owner清理，不退回无期限等待。每次等待不超过原剩余期限与1ms的较小值，EINTR返回原控制检查；不新增线程、进程复用或业务重试。当前参考内核满足此条件，旧内核缺少所需机制时明确失败，其他平台继续使用各自窄适配。

macOS／iOS／FreeBSD／DragonFly／NetBSD／OpenBSD适配由本次交换独占一个kqueue，借用原socket，未复制通道或child所有权。在写请求前按原PID登记一次性NOTE_EXIT；socket读写兴趣只在无进展且实际需求变化时增删，已写完请求不监听可写，响应EOF后禁用读兴趣，避免永久EOF／可写导致空转。最多接收三个固定事件（读／写／进程），只作为回到原读写／waitpid／控制检查的提示；事件、EOF或PID消失均不能单独证明成功。登记返回ESRCH或EINTR时关闭含有不确定登记的原队列，改建仅含socket兴趣的队列；不重复登记进程或重试业务。没有进程事件时，响应EOF后的同一队列仍有界等待并由原Child观察退出。

macOS的kqueue由内核保证不被fork子进程继承，worker的POSIX默认拒绝继承另保留，队列仍设置并回读close-on-exec；交换期间不重新取得launch准入，避免原child在其他owner持有准入时被额外阻塞。其他BSD／iOS的非原子队列准备计入原descriptor边界及期限，其他资源／事件错误明确失败并清理。就绪更新及等待期间每轮保留原剩余期限与1ms较小值，EINTR回外层复核；不因一个事件刷新总期限、不注册常驻或跨调用事件。兴趣更新被EINTR中断时，不假设任何子集已生效；下次按当前实际读写需求重新声明两项兴趣，包括原本未确认启用的禁用项，防止已观察EOF后残留可读或已写完后残留可写。正常无进展不再用毫秒poll或不足1ms盲睡眠，沿同一队列观察socket与进程；固定事件容量、按需兴趣和原owner回收控制资源。Linux继续使用原ppoll／pidfd路径，其他Unix继续原poll适配；BSD／iOS源码存在不授予运行资格。

启动直接子进程后的终态按阶段确定：先保存传输/协议/进程退出或 Runtime 的交换结果，再关闭通道并回收直接子进程；清理失败优先返回 `worker_cleanup_failed`。清理成功后做最终控制检查，已观察取消返回 `worker_cancelled`，其次期限到达返回 `worker_deadline_exceeded`，均可覆盖先前交换阶段的错误或成功；两者均未发生才返回保存的交换结果。启动前的参数、校验、编码、通道创建或启动失败在对应阶段返回，不把以上顺序扩展成覆盖所有阶段的全局错误排序。

通道、描述符及平台启动配置准备完成后，在记录spawn起点和真正启动child前再次按原取消优先、期限其次的顺序检查。若准备期间已停止，则以原BeforeSpawn阶段拒绝，释放本次通道而不创建child；共享边界争用及macOS锁外准备均计入原绝对期限，不在取得锁、离锁或切换启动实现时刷新。此检查不能中断已经进入的同步OS spawn，也不构成进程启动延迟上限保证。启动适配变化本身不证明历史初始化或尾延迟问题已解决，实际结果与限制仍按进度和执行记录核对。

## 宿主期限诊断

`worker_deadline_exceeded` 的静态错误码不变，受信 Rust 调用方同时取得固定大小的 `DeadlineReport`。仅宿主总期限错误带此报告，VM 的 `deadline_exceeded`、主动取消及其他错误不伪造宿主期限报告。报告没有源码、输入/输出正文、路径、PID、环境或异常文本，不发送给 worker 或插件，不成为脚本权限接口。

本地宿主的worker适配、授权调用与控件执行边界通过`CallError`保留原报告，CLI主入口按[本地错误与诊断约定](plugin-host.md#错误与验证)输出；服务端宿主继续使用自身`ServerError`边界。两者不共享错误状态，也不改变执行器错误优先级或worker响应协议。仅供诊断的数值不能授予能力、推断子进程已执行或作为历史超时已修复的依据。

| 字段 | 含义 |
| --- | --- |
| `stage` | 父端首次观察期限到达的位置：`before_prepare`、`before_spawn`、`exchange`、`response_validation` 或 `after_cleanup`；不是根因判断或分段耗时 |
| `elapsed_ms` | 首次观察期限到达时，从本次调用起点累计的父端单调时钟毫秒数；包含准备、启动、交换，以及当时已经发生的清理时间 |
| `spawn_started_ms` / `spawn_finished_ms` | 父端调用平台同步spawn前和成功取得直接child所有权后的累计毫秒数；macOS及Linux GNU／musl为`posix_spawn`，其他Unix为`Command::spawn`。未到对应边界为null，0表示已到达且不足1ms。同步spawn不能被此报告中断，这两个值不证明worker已读取请求、执行脚本或就绪 |
| `request_frame_bytes` / `request_written` | 编码后的请求帧总字节和已写入 OS 通道的字节，均含四字节帧头；编码前总数为零，写入不等于 worker 已读取/执行 |
| `response_received` / `response_frame_bytes` | 父端已收到字节和从合法长度头取得的期望总字节，均含帧头；头尚未完整/合法时后者为 null，不能据收满字节推导 JSON 合法或调用成功 |
| `response_eof` / `worker_exited` | 交换阶段是否已观察响应 EOF、直接 worker 退出；退出不表示成功，false 不断言其在实际时刻仍存活；不描述之后清理导致的退出 |

交换阶段先观察期限到达、清理后再次到期时，保留首次报告，避免把所有超时都记成 `after_cleanup`。清理失败仍优先返回其错误，最终观察取消仍优先于期限；仅在此前未观察宿主超时时，最终检查才生成 `after_cleanup` 报告。每调用的期限诊断只拥有一个进度值和可返回的自有错误，不持有通道、子进程、VM 或正文，也不积累历史。

三个时间值共用调用起点，向下取整并在u64上限饱和；未饱和时可用两个spawn时点的差值区分父端准备、spawn调用及启动后的时间，毫秒取整允许差值为零。饱和后不再据差值推断阶段耗时。首次期限报告中的时间与传输进度一起冻结，清理后的检查不能覆盖它。只在原有检查点及spawn前后采样，不增加线程、逐轮日志、历史样本或自动重试；这些字段用于缩小定位范围，不构成根因或低配性能结论。

## 调用阶段观测

受信Rust调用方将自有`ExecutionReport`可变借给唯一`execute`入口，返回的`Result`仍为原执行结果。入口每次重置报告；默认`elapsed_us=null`表示尚未观测，所有正常Result返回路径均填入总耗时，包括参数拒绝、启动失败、取消、超时及成功。父端时点不进入worker帧、插件接口或公共错误；新增worker阶段对象只经原响应帧返回。两类观测均不持有资源、正文、路径、PID、环境或凭据；执行器继续独占直接child与通道。异常展开不保证完成报告。

以下时点共用父端调用起点，单位为向下取整、u64饱和的累计微秒；未实际到达为null，0为已经到达且不足1微秒：

| 字段 | 实际观察边界 |
| --- | --- |
| `elapsed_us` | 唯一入口即将返回本次Result，包括已发生的显式清理与最终控制检查 |
| `prepared_us` | 请求校验及编码完成，尚未创建本地通道 |
| `launch_wait_started_us` / `launch_admitted_us` | 进入独占launch准入前／通过该准入及停止检查后进入启动回调；macOS默认拒绝继承路径不使用独占准入，两者为null。差值包括条件等待、调度及停止检查，不是锁或CPU时间；Linux GNU／musl已完成共享通道及POSIX属性准备，其他Unix的回调内还需创建通道 |
| `spawn_started_us` / `spawn_finished_us` | 同步spawn调用前/返回后，后者包括启动失败；与DeadlineReport仅成功取得Child才填的spawn结束字段分别定义 |
| `request_finished_us` | 整个请求写入且写半部关闭成功，不证明worker已经读取 |
| `response_first_byte_us` / `response_complete_us` | 首次读取响应字节、首次已知合法声明长度且实收恰好达到长度；完整字节不代表协议合法，之后尾随字节仍拒绝 |
| `response_eof_us` / `worker_exited_us` | 交换阶段首次实际观察EOF、try_wait观察直接child退出；两者没有固定先后，不以清理时kill/wait填退出时点，也不代表成功退出 |
| `validation_finished_us` | 实际调用响应解码并取得结果，包括协议错误或合法Runtime错误；不是业务提交或仅成功验证时点 |
| `cleanup_finished_us` | 原显式cleanup成功返回；清理失败或启动前拒绝保持null |
| `idle_wait_count` / `idle_wait_us` | 无进展分支的就绪等待或短睡眠次数、实际持续微秒累计，均饱和；包括该等待内的调度延迟，不代表CPU耗时或真实1ms唤醒保证 |

父端首字节之前包含worker启动、新VM、运行、调度及IPC等待，不能直接命名为VM或加解密耗时。时点区间重叠，不能相加；饱和后不能由差值推出准确阶段时间。新增报告和原首次期限快照独立，报告结束时点不得覆盖`DeadlineReport`的首次观察或改变清理、取消及期限优先级。调用方可选择丢弃报告；服务端宿主的固定容量保留及受信查询见[事件契约](events.md#有界执行样本)。

## worker 内部阶段观测

专用worker从`worker::run`入口建立独立单调起点，仅保留三个累计微秒：`request_read_us`为完整有界请求/EOF/JSON验证返回，`limits_applied_us`为读请求前资源限制安装及回读成功，`evaluation_finished_us`为runtime evaluate返回（含合法Runtime错误），均向下取整并u64饱和。限额安装、请求读取及VM执行均采样真实完成边界。精确对象字段名与顺序不变量为`limits_applied_us <= request_read_us <= evaluation_finished_us`，字段本身无业务权限；同值合法。父端、Response构造及受信控制解析器均校验该顺序；历史报告按其原产物解释。Response构造校验、编码/写出、退出和该入口前的exec、core禁用及参数检查不包含在这些边界内，不将首时点命名为纯读取耗时。

`Response::success/from_json/failure`默认显式worker:null供受信替代worker，`with_worker_report`仅接收合法固定观测；正常专用worker对成功及Runtime错误均附报告。出站`Response`字段私有，仅允许经过校验的构造器创建，不提供反序列化入口；writer借用该不可变值，完整编码并检查帧预算后才写出，保留write／flush错误，避免重复构建相同JSON树。父端使用独立的私有入站类型，在每次完整帧、EOF及成功child退出后，仍完整验证版本、精确字段、必需worker字段、JSON／错误码与报告；所有响应字段／数据均合法后才复制worker对象到本次ExecutionReport。合法Runtime错误也保留，协议错误或异常退出保持null。每次入口重置，不从旧调用继承。后续取消/期限可覆盖结果但不抹除已经实际取得的诊断，报告不改变接受条件。

worker与父端起点不同，不能相减得出跨进程阶段，也不直接比较其累计值；仅在各自同起点内解释区间，饱和后不推断精确差值。worker阶段仍为墙钟，不能区分CPU执行与OS调度，不作为来源/授权证明或自动调参依据。不得输出正文、异常、钥、PID、路径或逐步日志；无新增线程、取消通道、重试、持久数据及无限历史。服务端宿主沿用原三个最慢样本，管理完整行含LF仍最多4096字节。此增量用于缩小当前长尾定位范围，不宣称旧失败根因修复。

## 验证门槛

### Rust传输缓冲的寿命与清理

executor持有的明文帧由显式清理owner管理，遵守首次请求帧8MiB、响应帧1MiB、源码1MiB、输入／输出各64KiB及所属调用的原绝对期限。实际验证范围及待验状态见[进度](../../development/progress.md)。

请求及响应编码在写入时检查帧总预算，拒绝超额部分，不先完成超额编码再判断。请求按源码和输入的 UTF-8 长度加 96 B 估算容量。单个字段达到 64 KiB 且按页抽取的字节含转义字符时，计入整个字段的 JSON 转义开销，避免大帧反复搬移并清理旧分配。响应按正文长度加 256 B 估算。两者预留容量均受各自帧上限加 4 B 帧头约束。JSON转义使实际长度超过提示时，编码帧仍按实际需要有界增长；如须更换allocation，复制至新缓冲后清零旧allocation及其剩余capacity再释放，不让标准Vec隐式realloc留下本层旧帧副本。编码扩容瞬时同时持有旧／新两块，资源核算按两份帧容量计；预留不改变线格式、实际总预算、校验、清零或交付条件。

父端的 `ResponseFrame` 独占一次交换的接收缓冲。首读进入 4 KiB 可清零缓冲，帧头允许分片。读齐 4 B 帧头后先核验非零及 1 MiB 正文上限，并拒绝已读入的尾随数据。含头总长不超过 4 KiB 的响应直接留在原缓冲中解析。更大的响应按含头总长一次分配，只迁移已收到的字节，随后清零原缓冲。后续每次最多读取 4 KiB，直接写入最终位置。解析器仅可借用已接收的前缀。完整帧后用独立的 1 B 缓冲确认 EOF，任何额外字节均拒绝。大帧头即使未跟随正文也可能触发整帧分配，按原并发上限计入最坏容量。

首字节时点在成功读取后、校验或分配前记录。每次读取维持原控制复核节奏、1 ms 等待上限、绝对期限与错误优先级。结果交付前须确认 EOF、直接子进程成功退出且通过最终控制复核。传输帧和临时接收缓冲由本层在正常、拒绝、取消、期限及正常 panic 展开时清零。执行器负责关闭通道并回收子进程。

Request解析的源码／输入和入站WireResponse的kind／data在每个完整字符串字段反序列化返回时即由清零owner接管；后续缺字段、字段类型错误、重复／未知字段、截断及其他解析拒绝也清理此前已接管的字段。完整Request／Response继续在释放时清理。请求从临时解析owner转入Request，成功响应从WireResponse转入执行器时不复制正文；临时解析字段的保护不等于serde内部解析过程／scratch全部受控。

执行器在交换返回后、释放请求帧和显式child清理前，立即保护已解析的成功正文，贯穿清理及最终取消／期限检查；清理失败、取消、到期或正常panic展开均清理这份未交付正文。只有原显式清理和最终控制检查全部通过，才将正文所有权转移给原调用者，接收方负责其后寿命。worker在求值完成后释放请求，避免等待响应发送时仍保留请求副本。序列化／反序列化库内部scratch、尚未返回完整字段的部分解析分配、需要解析结果的调用方值树、VM内存、调用者原输入、已交付结果、OS socket缓冲、寄存器／编译器副本、交换区、强制终止及崩溃转储不在本层清零保证内；核心仅校验索引的借用及自有键清理分别遵循[同步脚本与结果](plugin-host.md#同步脚本与结果)，不以局部清理宣称绝对无泄漏、完整秘密隔离或修复入口前等待。

验证正常 JS/编译后 TS、脚本异常及 VM 超时/OOM、输入和转义后帧边界、无输出/崩溃、worker 不读请求、截断/超大/非法/额外响应、预取消/执行中取消、截止与结果竞争、失败后正常调用和直接子进程回收。最终授权仍须在结果提交时复核。

原独立worker参考验证只提供F-03局部证据；F-01/F-02客户端交付及身份／密钥可见性分别按[进度](../../development/progress.md)验收。公开请求寿命与取消检查不扩大完整沙箱、不可信插件开放或平台资格。

## 交互式客户端计算

交互帧的u32大端长度包含一个固定标记字节0x02，其后才是完整JSON；JSON仍最多64KiB，帧仍受原1MiB上限约束。请求及继续回复共用此格式，未标记的旧交互帧拒绝，不与版本1最终响应互猜。worker在交互前即可返回最终错误响应；父端必须先验证完整最终帧、独立EOF、直接child成功退出并显式回收，才保留原runtime错误，不得派发给Host或报告为插件请求格式错误。无交互的提前成功、尾随帧及失败退出拒绝，回收失败不可掩盖。

P2P异步调用按[直连契约](peer-connections.md#隔离异步调用与权威检查的增量边界)使用显式交互请求；普通同步协议及其Promise拒绝不变。入口只允许一次peer请求和一次继续，首次请求帧限8MiB，后续帧限1MiB，交互JSON限64KiB，不能由消息选择Host／插件／资源或系统调用。每调用新进程／新VM，原身份、标准通道、FD、core、地址空间与系统调用拒绝先于读取请求；宿主等待计总期限，VM活跃求值累计原100ms。Linux实际资格按[当前证据](../../development/progress.md#p2p剩余闭合点)判断，不由协议存在自动取得第三方资格；macOS仍限精确准入第一方。

2026-11-19诊断增量由实现者在实施前自查，非独立审计。交互执行失败在同一`ExecutionReport.interaction_failure`保留父端阶段、静态原因码、已验证的worker时点，以及清理／最终控制错误覆盖执行错误时的一层prior。此字段只在失败时序列化，普通调用报告字段保持原格式；无失败的报告不携带额外诊断。

`cause`和可选`prior`分别包含固定`stage`、`code`；`worker`为合法最终响应内的原三时点或null。阶段为prepare、spawn、request_write、request_read、request_validation、host_exchange、reply_write、response_read、response_eof、worker_exit、response_validation、cleanup、after_cleanup。首次终态错误用request_validation，成功Host交换后的续算终态用response_validation。Host回调错误只记录固定host_exchange_failed，不复制任意回调字符串；其他原因沿原执行器／严格runtime错误码。清理成功后才记录cleanup_finished_us，不能把清理返回错误写成完成。

CLI在交互worker失败时向stderr写一行小于1024B的`worker_interaction `前缀及上述JSON，再由原入口报告最终操作错误码。没有额外stdout、明文落盘、常驻观测或第二个执行owner；不含源码、正文、路径、身份、网络端点、秘密或异常文字。stderr写入／刷新失败保持原失败退出状态，不重试、改用私密结果通道或宣称诊断已写入。调用结果和诊断分别解释：交换后的续算失败仍是peer_exchange_unknown，底层deadline_exceeded等仅用于溯源，不能触发重放或取得授权。历史失败不因增加诊断或后来通过自动关闭。
