# M1 独立插件执行与回收记录

日期：2026-11-05。状态：独立worker本地切片持续维护，既有受限契约已交叉评审；专用映像候选因首请求期限失败未采用，本轮已完成一次正常host自worker的有界首次调用分段诊断。首项主要长区间位于最早Rust main标记前，具体原因仍未确定；缓存诊断不提供生产性能或安全资格。生产保留单一实现及原保护/预算，本轮生产standard/soak与整体出口结果分别见[收尾核对](closeout.md)、[性能记录](performance.md)及[进度台账](../progress.md)，不由历史候选失败替代当前产物结果。契约见[执行进程](../../contracts/host/worker.md)，决定见[ADR-0007](../../decisions/0007-worker-process.md)；基础授权/VM/SDK的行为和审查见[本地宿主记录](local-host.md)。

## 就绪等待与退出边界

2026-11-05，E-WORKER-WAIT-01根据[受控对照](performance.md#就绪等待的受控对照)在同一执行泵中采用有界socket就绪等待，删除原响应尚未结束时的固定sleep；只复用既有nix版本，不保留运行期切换或旧实现分支。EOF后及不足1ms余量的短睡眠承担不同的退出/计时职责，避免HUP忙等。总期限、取消、错误优先级及child/socket唯一所有者保持，具体行为见[worker契约](../../contracts/host/worker.md#截止取消与回收)。局部读取延迟下降不等于整个调用或126.5ms大尾已修复。

新增公开执行器旅程返回合法原值与报告后关闭写半部，通过测试私有ready/release屏障保持child存活；观察窗口内调用必须仍未完成，再显式释放退出，要求接受原值、直接child已回收及fresh调用恢复。断言前先release/join，夹具与执行器各自有期限；该回归保存退出语义，原sleep也能通过，不称生产错误红绿。已有分片、背压、取消、期限、坏帧及EOF/退出独立边界继续回归。完整结果与身份见`.cache/wait-causality/validation.json`及[进度](../progress.md)。

## EOF后退出观察与未采用候选

2026-11-05，E-WORKER-EXIT-01在缓存诊断中以该轮Release真实worker执行160次null计算，16次/秒，全部正确回收。单一观察线程只拥有每次调用的kqueue退出通知，不拥有或回收Child；父端保留原控制、完整帧、EOF、成功退出与清理职责。160次注册均早于父端观察退出，通知仅是实际退出时间的上界。父端观察退出减通知的p50/p99/max为1242/1296/1316µs，父端EOF减通知为−35/15/18µs；154次恰有一次EOF后sleep，也恰是154次退出观察差超过1ms，sleep实际p50/p99/max为1268/1303/1308µs。这支持本次诊断约1.2ms父端退出观察开销，未复现或解释原约18ms区间。方法、原始记录及身份冻结于`.cache/worker-exit/experiment/METHOD.md`和`validation.json`，缓存内已记录注册不合格时的拒绝规则，无选择性删样。

随后从同一无观察线程的诊断源码固定交错运行8批，每批40次，顺序B/C/C/B/B/C/C/B，基线与候选各160次。候选仅在首次EOF后等待退出时yield一次，后续仍回原1ms sleep及控制检查；320次均正确回收。候选133次yield后仍有120次sleep；EOF至父端观察退出的p99从1301变成1304µs，整个执行器p99从16.327变成34.218ms，未取得收益，故不采用。不将有限对照中的更长尾部或CPU变化单独归因于yield。两次诊断均以nearest-rank计算p99，与浏览器的取整方法及资源范围不同；缓存工具CPU包括观察、序列化和worker，不能充作产品资源验收。完整批次、差异与身份见`.cache/worker-exit/yield-compare/METHOD.md`和`validation.json`。

该轮生产未增加yield、观察线程、队列描述符、依赖或运行期开关，原安全与所有权边界保持。[收尾基线浏览器p99为30.5ms的失败](closeout.md#收尾基线release的真实常规验收)及原约18ms区间保留原报告，该轮未取得稳定20ms的证据；后续固定对照和诊断见下节，本轮生产结果由上述收尾核对及性能记录维护。缓存实验及其结果只经过项目内部复核。

## 同次启动诊断与开源设计适用性

2026-11-05，E-WORKER-STARTUP-01继续定位长尾，生产执行器、worker、依赖版本和原Release均未改变。先比较浏览器控制器的查询开销，再用缓存诊断配对公共单调时钟与各自CPU时钟；没有删除加密、开始/最终授权、完整帧、EOF、成功退出或显式回收。

控制器候选只在原发生器运行期间等待计划时长，再在原总期限内查询完成；原160项、16/s、两主体、2秒drain、250ms资源采样及所有门槛保持。四批固定A/B/B/A，各自使用新服务和两个隔离浏览器上下文，运行原完整功能、恢复与standard旅程。每批160项全部接受并观察，丢失/重复/未知/协议错误均零，资源预算通过；结果如下，未选择性重跑：

| 批次/控制器 | p50 / p99 / max | 完成查询次数 | 控制器CPU时间 | 结论 |
| --- | --- | --- | --- | --- |
| 1，原查询 | 8 / 11.5 / 15.5ms | 776 | 0.276015秒 | 原门槛通过 |
| 2，候选 | 11 / 16.5 / 21.5ms | 9 | 0.226135秒 | 原门槛通过 |
| 3，候选 | 10.5 / 44 / 106.5ms | 9 | 0.198623秒 | p99及max失败 |
| 4，原查询 | 9 / 37 / 91.5ms | 772 | 0.280548秒 | p99失败 |

减少查询未获得稳定尾延迟收益，候选不采用，且控制器CPU不属于产品资源指标。原始报告/命令/日志及汇总在`.cache/latency-control/independent/`、`independent-*.{json,log}`及`independent-summary.json`。此前共享服务的多批夹具将前批历史混入观察，不能作为产品重复或验收证据；随后UI准备又在首批前失败。两次无效方法、原始数据和汇总文件名碰撞记录分别保留在`invalid-initial.json`及`corrected/invalid.json`，不筛除历史后重算。一次执行申请被拒，后续获准并完成上述独立对照。

缓存诊断使用已锁定nix的安全时钟接口，父线程及worker均以`CLOCK_MONOTONIC`三元读界关联，CPU分别只在自身线程/进程内比较。保留四个最长等待和原三个lifetime慢调用，不增加观察线程、优先级、系统trace或自有spawn；原250ms资源采样另记录最多512个查询区间。仅缓存数值控制行预算由4096变为16384B，保守上界10438B含LF；业务和IPC预算不变。已修正入口采样抢先于原控制检查，以及失败终态中不完整诊断槽被二次拒绝两处缓存问题。初次产物和修正产物分别保留，最终配对身份见`.cache/latency-scheduling/validation-final.json`，不能混用原控制器/worker。

实际只运行一次完整standard诊断，160项全接受/观察且零丢失/重复/未知/协议错误；p50/p99/max为9/14.5/23.5ms、RSS8912KiB、单核平均CPU2.297%，原证书负向、恢复和停机通过，58.3秒退出0、无遗留后代。**这是带额外采样的诊断配对，不是生产稳定20ms资格，也不覆盖上表37/44ms失败。** 缓存Release构建和all-targets编译通过，后者不是功能测试执行。原始命令/报告和只读分析分别为`standard.json`、`standard-report.json`及`standard-analysis.json`。

其中仅一条保留executor样本精确匹配到负载内的subject1/request206，端到端15ms、executor13.948ms；该样本不是本次浏览器最慢项：

| 同次区间 | 公共单调时钟区间 | 含义 |
| --- | --- | --- |
| 父端开始spawn→worker最早Rust main | 11.108–11.113ms | 已确定主要间隔在main前，尚不能归因dyld或OS调度 |
| worker main→run入口 | 0.001–0.006ms | 参数分派本身不支持毫秒级收益推断 |
| 读完请求→限制应用成功 | 0.007–0.008ms | 保留原限制及失败行为 |
| 限制完成→evaluate返回 | 1.763–1.767ms；自身CPU约0.736ms | 包含VM创建、脚本求值、结果处理及VM析构，不等于编译耗时 |
| evaluate返回→父端首响应 | 0.074–0.078ms | 不支持优先重写响应编码 |
| 完整响应→观察成功退出 | 约0.652ms | 必须继续等待EOF及成功退出 |

另两条lifetime样本的main前间隔约280/130ms均在负载前，不借作本次load p99根因。44次资源查询最长42.717ms，但request206慢区间无查询重叠，不能据此认定或排除所有采样干扰。墙钟远大于自身CPU仍不能区分内核阻塞、定时器延后和调度；未采集真实内核就绪/退出时刻。不同采样界的短段也不作精确wall−CPU归因。

针对上述证据，只读取维护者官方实现；原文、URL、UTC、SHA-256与有限结论保存在`.cache/latency-upstream/`。这些来源提供机制与限制，不把上游性能数字转为本项目收益，也不构成依赖准入或稳定版选型。

| 官方来源 | 可借鉴机制及本项目决定 |
| --- | --- |
| [Chromium Linux zygote](https://chromium.googlesource.com/chromium/src/+/main/docs/linux/zygote.md)及[启动所有者](https://chromium.googlesource.com/chromium/src/+/main/content/browser/zygote_host/zygote_host_impl_linux.cc) | 分摊可信初始化并管理进程版本、句柄和沙箱；文档明确Linux方案，Mac/Windows按需exec。当前不接入forkserver、常驻VM或待命进程池 |
| [Mozilla ForkServer.cpp](https://hg.mozilla.org/mozilla-central/raw-file/tip/ipc/glue/ForkServer.cpp) | 预载伴随单线程/分配器假设、FD/环境重建、stdio清理、随机状态重置及waitpid管理；不能从多线程Rust宿主直接fork来替代现有owner |
| [Rust 1.99.1 Unix process](https://github.com/rust-lang/rust/blob/1.99.1/library/std/src/sys/process/unix/unix.rs) | 标准库已有满足条件时的posix_spawn路径；保留Command、绝对受信路径、清环境和原工作目录，不自写spawn。源码条件不是本轮系统调用轨迹实证 |
| [libuv设计](https://docs.libuv.org/en/v1.x/design.html)及[Tokio调度说明](https://github.com/tokio-rs/tokio/blob/master/tokio/src/runtime/mod.rs) | 就绪通知、最近期限、有界任务及收尾所有权；本项目已有队列唤醒和有界poll，公平性不提供固定20ms保证，无依据引入新运行时或重做已否决等待候选 |
| [rquickjs安全政策](https://github.com/DelSkayn/rquickjs/blob/d7ef5eeae702fea24c03643064de454f1c1dd4b0/SECURITY.md) | 实际绑定QuickJS-NG，不可信字节码等价不可信nativecode；当前不通过字节码缓存、共享Runtime/Context或改变普通脚本语义换性能 |

上述证据支持把专用worker映像作为有限候选，其实际结果见下节。预启动一次性空白进程会新增ready身份、空闲期限/预算、授权消费及补充进程的生命周期，当前不纳入实现；跨进程编译缓存需先证明编译瓶颈，并解决精确引擎/架构/源码绑定与派生物保护，该样本不足2ms的完整evaluate区间不支持这些复杂性。

## 专用worker映像对照与本地执行职责

2026-11-05，E-WORKER-IMAGE-01在`.cache/worker-image/source/`从原258份文件构建唯一worker处理体的基线宿主及专用候选入口。两者均沿原有界请求、资源限制、fresh VM、响应及正常退出，不改变执行器、依赖或预算。基线/候选分别1766624/1545456B，减少221168B（12.52%），直接动态依赖均仅libiconv及libSystem；体积变化不等于启动提速。缓存20项Release执行/参数测试、两份各1项Release测试程序内的资源限制外层旅程、fmt及严格all-targets Clippy通过；执行过程使用原 3 秒测试预算，1 秒生产期限需单独验证。最初夹具编译错误和后续AppHandle适配错误均在计时前修正，原始记录保留。

进程级比较使用同一夹具、真实Host开始/最终授权、实际准入的合成聊天JS及原执行器，交替两主体、16项滚动历史、每四次512字节输入；每次完整校验state/view/events后才提交。预定B/C/C/B/B/C/C/B，每批40次、16/s，首次请求保留且无未计时预热；前置功能检查已启动过产物，不声称冷文件缓存。比较门槛预先固定为p50/p99均改善至少10%、四个相邻配对至少三次p99获益、整组child CPU增幅不超过5%、max不增加且全部正确/回收；仅通过才进入完整浏览器验收。它不含Engine/TLS/浏览器，不提供产品资源或端到端资格。

实际只运行前两批便按硬失败停止，未重跑或筛样。基线40/40正确，首请求637.957ms；候选39/40正确，首请求在1000.915ms返回`worker_deadline_exceeded`，后续第一条新调用772.907ms成功。失败调用已写完请求，但未保留首响应、完整帧、EOF、退出观察或worker报告；原清理完成、外层未超时且无遗留后代。未观察退出不等于未回收，无worker报告也不能证明未进入main/VM。发生器仍沿原计划，迟到累计；不能剔除首请求、用39条成功样本宣称收益，或把失败归因加密、VM、dyld或调度。结果为`complete=false/candidate_adopted=false`，未开展浏览器/持续负载；失败属于未采用的缓存候选，不能据此标记当前生产产物失败。方法、原始两批、源码/产物和最终核对见`.cache/worker-image/METHOD.md`、`comparison.json`及`validation.json`。

生产只采用独立的职责整理：将原`worker::evaluate`函数原样移至私有`local_execution::evaluate`，由其定位当前二进制并交原执行器；`worker`仅处理子进程请求、限制与VM。旧函数及调用已删除，保持单一自执行worker入口，无专用二进制、路径开关、兼容别名或回退。1秒总期限、100ms VM预算、开始/最终授权、完整帧、EOF、成功退出及唯一回收owner保持。该轮完整M1检查265项Rust功能＋1doc、56项SDK/Web、95项Python及20项已含真实回环TLS/网络通过，fmt/严格Clippy/类型/debug/CLI与锁定离线Release通过；职责调整不宣称降低延迟。旧Release的37ms浏览器结果保留原身份，该轮新host尚未测量；随后首次调用分段诊断已完成，见下节，本轮生产端到端结果单独见[收尾核对](closeout.md)与[性能记录](performance.md)。测试夹具、测量方法和缓存候选经过内部交叉复核。

## 首次调用的有界分段诊断

2026-11-05，E-WORKER-FIRST-START-01从259份冻结生产基线另建缓存诊断，使用正常host自执行worker，不使用上述专用候选。固定一次40次、16/s的真实Host开始/最终授权与准入合成聊天旅程，交替两主体、16项滚动历史及每四次512B输入；首项和全部发生器迟到保留，无预热或自动重试。40项业务及诊断均通过，2.932636秒退出0、无超时及遗留后代，源码/产物身份未漂移。完整方法、262份诊断源码及8路径差异、构建/合成检查和本次原始报告保存在`.cache/m1-closeout-ready/diagnostic/{METHOD.md,identity.json,changes.patch,run.json,run-report.json}`；不是冷文件缓存或独立安全审计的证明。

缓存执行器仅删除原stderr置空覆盖，由夹具为每次worker显式提供非阻塞匿名fd2；原请求/响应IPC、Child唯一owner、1秒总期限、100ms VM、授权和EOF/成功退出/回收保持。最早已插桩Rust main、run入口、读完请求、限制完成、evaluate返回五处各写一个32B数值记录，父端在execute完整返回后最多读取161B、8次，不新增线程或修改生产/worker响应协议。40项均五记录、160B、EOF及两次读取；截断/超额/坏序/无EOF明确拒绝，原业务错误与诊断有效性分别保存。同次`CallError.code/deadline_report`及原`ExecutionReport`已保留，本次均无期限错误，不能声称已取得一次真实期限失败的新增阶段报告。

父线程和worker分别记录公共`CLOCK_MONOTONIC`前界、自身CPU、公共时钟后界，CPU只在各自线程/进程内比较；父端只夹住execute及收集，不能把原`Instant`累计时点换算或跨域相减。首项原executor为317.062ms，公共时钟分段如下：

| 首项区间 | 公共单调时钟夹界 |
| --- | --- |
| 父调用前→最早Rust main | 311.358–311.369ms |
| main→run入口 | 0.083–0.093ms |
| run入口→请求读完 | 0.514–0.517ms |
| 请求读完→限制完成 | 0.051–0.054ms |
| 限制完成→evaluate返回（含VM析构） | 2.686–2.697ms |
| evaluate返回→父execute后 | 2.316–2.326ms |

首项worker至最早main累计进程CPU6.738ms；main→run、run→read、read→limits及limits→evaluate的同域CPU增量分别0.091/0.516/0.052/2.652ms，父整个execute线程CPU增量6.020667ms。原`WorkerReport`从run起算的read/limits/evaluate为510/562/3250µs，原求值区间2688µs。新增相邻marker区间含前一记录写入和采样成本；自身CPU采样窗口与墙钟夹界不同，不做精确wall−CPU或CPU≤wall断言。

40项全保留的executor p50为8.176ms；nearest-rank的p99/max均317.062ms（40项时p99取最大），沿浏览器既有`floor((n−1)×.99)`则p99为11.692ms、最大仍317.062ms，不能借分位算法隐藏首项。发生器迟到p50/max为5.028/254.768ms，第二项最大，随后依原计划累计201.297/147.332/93.978/38.446ms，未重置时刻。公共调用前→main的p50为5.321–5.325ms，limits→evaluate的p50为0.811–0.814ms；诊断收集p50为8–9µs、最大15µs，worker/父端时钟单个夹界最大11/4µs。上述是有限诊断分布和开销，不取得生产或浏览器资格。

首项主要长区间位于最早main标记前，但起点包含请求准备及IPC创建，不能称精确spawn→main；也不能确定dyld、代码签名、文件缓存、调度或加密为根因。没有交付某marker仅表示未观察到该记录。上述专用候选1秒失败及旧18ms区间保留原证据，本次成功不证明它们已经修复，亦不把未采用候选失败归于当前生产host。后续若复现，以新增测量定位原因。生产 standard／soak 测试和 M1 验收状态由[收尾核对](closeout.md)、[性能记录](performance.md)及[进度](../progress.md)维护。

## 继承文件描述符的边界

2026-11-05，缓存诊断使用固定Rust1.99.1和当前真实`ekdys-executor`，父进程显式持有非CLOEXEC合成文件句柄，另以Rust新开CLOEXEC句柄作对照；受信原生替代worker仍走原完整帧、EOF、成功退出与回收。两项对照的结果分别为可读取/不可读取合成标记，构建及观察退出0、无遗留后代。它证明当时的Command适配不关闭上游显式可继承的额外描述符；当前Darwin已由默认拒绝继承的posix_spawn替代，适用范围及启动目录见[worker契约](../../contracts/host/worker.md#本地通道与帧)，原证据不作为当前实现结论。此历史结果不证明JS能访问它们、引擎已逃逸或App Sandbox生效。受信调用方须管理额外句柄继承；本轮独立App Sandbox的有限拒绝/恢复证据见[参考边界](reference-boundary.md#现代隔离的本机有限实证)，实际worker集成仍须单独验证，不以env_clear、cwd或NOFILE上限代替。

诊断及16个外部依赖的版本/checksum与根锁匹配，源码、命令、实际产物和结果位于`.cache/m1-isolation-review/validation.json`及`actual-result.json`。未增加生产FD扫描、unsafe/pre_exec、自有spawn、依赖或开关；当前仍只开放精确准入的第一方执行范围。Apple已弃用sandbox接口的否决及现代候选边界保持[ADR-0014](../../decisions/0014-m1-reference-combination.md)，本次有限证据不能关闭完整隔离出口。

## worker 内部阶段观测

2026-11-05，针对上一轮持续负载request849的宿主executor106.806ms、请求写完→首响应105.121ms，补齐唯一内部worker的固定阶段观测。此前就绪等待候选已因未取得收益证据撤回，此观测轮未重新引入；父端等待、1秒总期限、100ms VM预算、授权提交与child回收条件保持。

生产仅在worker run入口起算，完整请求/EOF/校验返回、资源限制成功、runtime evaluate返回三处采样。成功及合法Runtime错误经原Response附固定worker对象；受信替代worker显式null合法，旧缺字段拒绝，无兼容解析。父端所有者仍在完整响应、EOF、成功退出及字段/数据验证后复制，失败新调用先重置。worker与父端独立起点，不跨进程相减；阶段是墙钟，尚不能判CPU或OS调度。契约以[内部阶段观测](../../contracts/host/worker.md#worker-内部阶段观测)为准。

旧生产在正常→缺worker响应→直接child回收→新调用恢复后仍错误满足新协议接受，实际红退出101；完整旧源码与原日志保留。新回归扩展为正常null→合法三时点→缺失/类型/逆序/重复/转义重复/超界/错误业务数据拒绝且不继承→合法Runtime报告→截断/异常退出/取消/期限拒绝→新调用恢复。实际内部worker同时验证正常、脚本错误、spawn前拒绝清空及新执行；出站构造器在输出任何字节前拒绝坏报告，入站帧另作完整验证。三槽最大值及4096B含LF预算、工具同一控制管道17条损坏报告明确拒绝后恢复均覆盖；不将替代Python worker的合成时点当实际VM阶段。

复核覆盖协议时点、执行器测试、控制数据解析和故障恢复。均属同任务协作，不是独立安全审计。244文件基线、红绿源码/命令/最终身份及Release浏览器结果统一归档于`.cache/worker-observations/validation.json`，本轮功能、实际测量和M1剩余状态只在[进度](../progress.md)登记。此增量是定位能力，不宣称延迟已优化或旧故障已修复。

## 调用阶段观测与有界样本

2026-11-05，E-EXECUTION-STAGES-01将上轮提出的慢成功调用观测落实到唯一生产执行器。受信调用方将自有固定大小`ExecutionReport`可变借给`execute`，入口先重置，全部正常Result返回路径填入总耗时；未到阶段显式null，默认报告不伪装零耗时执行。独立私有report模块只维护13个时间/计数字段；精确边界以[调用阶段契约](../../contracts/host/worker.md#调用阶段观测)为准。EOF与直接child退出分别首记，不强加先后，不用清理时kill/wait冒充交换阶段已退出；原`DeadlineReport`仍冻结首次期限观察，错误、取消与清理优先级保持。

事件服务沿原窄Evaluation接口同步借用报告，Engine在应用返回后收一次；扩展在线程内自有报告，再由原InFlight的唯一join owner在poll或shutdown转交。Engine独占固定3槽的寿命最慢样本与饱和计数，独立受信stdin `executions`查询沿原4KiB含LF预算返回，不扩张原metrics或公开WSS/SDK。初始化/显式重启、客户端、扩展通知、扩展调用应用分类明确；只有客户端关联已验证主体编号及请求号，两个主体同号可区分。报告中的成功仅表示执行器返回成功，后续业务输出或授权复核仍可拒绝提交，见[有界执行样本契约](../../contracts/host/events.md#有界执行样本)。

本轮增加父端检查点和原无进展sleep的实际时长观测，不改变等待方式、VM预算、期限、队列或隔离机制。每调用只写固定数值，保留样本不含源码、正文、路径、PID、异常或令牌；不增加诊断线程、全局日志、常驻worker或依赖。CLI仍走同一执行器并可丢弃报告；诊断不取得授权或资源所有权。首字节之前仍混合启动、新VM、计算、OS调度和IPC，不能据此单独归因为VM或加解密。

定向业务验证已完成：Engine39项和actor8项通过，其中新增双主体同号→无效输出/执行失败拒绝保态→修正及重新授权恢复、扩展晚成功不得提交→poll/停机仅收一次→新扩展调用恢复，以及受信查询不广播/不改变metrics后继续双主体业务。合成耗时只用于确定性样本保留，不充作性能测量。执行器真实子进程旅程覆盖预取消/参数拒绝、启动失败、分片、完整帧后缺EOF、EOF后不退出、协议/退出错误、回收与新调用恢复，并保留首次期限快照。最终完整M1检查通过：256项Rust功能＋1doc（17项真实网络已含、0过滤、5原忽略）、54项SDK/Web、79项Python，格式/严格all-targets Clippy/类型/debug/四CLI及69文档通过；完整命令退出0、84.516秒。初集成静态失败只涉及调用迁移和Clippy断言，不称生产红绿。四种类别各以三份全饱和时间/计数及64字节错误码编码，含LF最长2083字节，见`.cache/execution-stages/control-budget.json`。锁定离线Release退出0、10.654秒且无告警；worker/component的standard各三轮分别退出0、35.507/21.661秒，worker的64KiB输入输出/源码并发4每轮均128/128，预期错误和过载拒绝仍单列，故障后恢复通过；worker首轮小调用并发4的p99仍为54.747ms，不把基准通过写为长尾稳定或观测零开销。真实双Web持续负载的执行申请被工具审批拒绝（`Rejected("rejected by user")`），未启动、未生成本轮浏览器报告，未重试或换工具绕过，见`.cache/execution-stages/browser-soak-denied.json`；完整检查中的17项真实TLS/网络不能替代浏览器验证。源码、命令、日志及产物以`.cache/execution-stages/validation.json`汇总，性能边界见[性能记录](performance.md#当前局部审查与测量)。接入工具后，验证并复核执行器、Engine 与 actor 的实际调用。当前未取得新浏览器端到端延迟结论，不关闭112/133.5ms及历史期限故障或M1出口。

## worker 进程资源限制

2026-11-04，本轮在真实内部worker增加Unix进程资源适配，位于私有`apps/ekdys-worker/src/invocation/limits.rs`：当时在完整有界读请求后、VM前收紧自身限制；当前已前移至读取请求前并增加逐项回读，见同一worker契约。继承值只降不升，任一失败不执行源码。预算和精确边界以[worker契约](../../contracts/host/worker.md#worker-进程资源限制)为准；该批父进程和core/runtime未设置限额；当前Unix二进制入口已增加显式CORE软／硬限额归零及复核，范围见[数据保护](../../security/data-protection.md)。既有nix0.31.3仅由host的Unix依赖开启resource，Cargo.lock只增加host→nix边，无新第三方版本或自有版本变更。保留退出78与独立LimitsUnavailable让父端沿原清理/取消/总期限顺序返回具体原因，JSON响应和VM错误名单不变。

一条实际子进程旅程涵盖普通限制→更严继承soft12/hard16→描述符EMFILE及释放恢复→文件超限拒绝且保持零长度→CPU信号终止→新子进程正常执行，并确认父四项限制原样；复用现有5秒双输出/直接child owner。四个私有ignored helper只允许精确独立子调用，不在共享测试进程收紧限制。另一个公开executor旅程执行正常→受控退出78→直接child已回收→新调用恢复；这是启动错误映射取证，没有制造真实get/setrlimit系统调用失败，也不是进程树审计。

最初文件helper错误地强制要求信号，不接受实际EFBIG，实际先返回FileTooLarge再因测试panic留下诊断；两个失败日志保留。最终只允许“精确EFBIG并成功marker”或“SIGXFSZ且无panic诊断”，父检查零长度、清理、CPU终态及恢复均保留。对照适配测试、代码和日志进行内部复核，未发现阻断问题。

最终完整M1检查通过：245项Rust功能＋1doc，含真实回环TLS、54项SDK/Web逻辑、60项Python，4个helper与1项容量测试忽略；格式/all-targets Clippy/debug及锁定离线Release通过。最终Release的worker和component各standard三轮通过，worker三轮64KiB/并发4均128/128，无额外错误；有界过载拒绝和预期VM故障仍按原规则记账。完整基线/最终源码、检查、差异与报告见`.cache/worker-resource-limits/validation.json`；新通过不关闭历史偶发期限或事件长尾，不宣称低配、高在线、长期稳定、RSS/文件网络沙箱或不可信插件资格。官方API语义仅参考本机Apple SDK的getrlimit.2，最新平台维护政策未另行核对。

## 分片与退出边界回归

2026-11-04，本轮保留三项有实际故障含义的验证增量：公开execute接收拆开的4字节长度头及多段含中文/emoji的8KiB正文，完整值不变、直接child已回收，再正常echo；原主动取消旅程增加response-eof-then-hang，在合法响应已关闭写半部但worker仍活着时取消、回收并恢复；私有真实socketpair旅程由测试自己持有peer，直接child已成功wait仍不得用退出替代响应EOF，80ms总期限报告worker_exited=true/response_eof=false，显式cleanup后新交换恢复。没有派生后代或新增生产测试入口。

执行器就绪等待候选经过源码/契约审查、功能检查和真实浏览器观察，但没有取得收益证据，已完整撤回生产/helper/直接依赖及候选专用测试。当前unix.rs、executor Cargo配置和全部依赖图与本轮210文件基线逐字匹配；上述业务边界测试保留，不恢复被替换的兼容入口。候选p99/max54/145ms与旧产物对照29.5/49.5ms均不满足严格25ms p99，不能由各一次报告推断根因或提升；原始失败、源码和产物身份保存.cache/worker-readiness/，细节见[事件记录](events.md#执行器候选与未通过结果)。历史64KiB/并发4与startup期限仍未关闭。

## 专用计算入口与启动边界

2026-11-07在当时M2的A／B原分组交界，将计算入口拆为专用`ekdys-worker`可执行程序。原`invocation.rs`及`invocation/limits.rs`保持唯一实现，宿主删除`--m1-worker`分支；新入口只做普通Unix CORE0保护、额外参数拒绝、原请求执行和静态错误退出。Host的grant、开始／最终授权与提交仍在父端，父1秒及VM100ms／8MiB／256KiB、帧与进程资源预算不变。没有新增crate、依赖、池、常驻进程、预热策略、重试或期限放宽；原独立性能工具已有的测量前预热保持原方法。

本地CLI按`current_exe()`父目录及平台`EXE_SUFFIX`定位`ekdys-worker`；两文件须同时部署在受保护目录。缺失明确失败，不搜索PATH／环境变量／调用cwd，也不回退宿主；固定可移植安装文件名不是开发机路径。事件服务保留操作者显式可信路径、组装时绝对化，不附额外参数。名称和位置不认证二进制来源，不构成OS沙箱或平台支持资格。入口、退出及安装规则以[worker契约](../../contracts/host/worker.md#启动入口与安装布局)为准。

新增两条真实旅程：旧flag／help／非UTF8参数和宿主旧模式明确拒绝，随后原1秒内完成合法帧、EOF、退出及回收；两bin迁移到含空格／引号路径，从独立cwd调用，缺worker时即使cwd／PATH有合法诱饵也拒绝，退出7的失败替代程序明确报错，显式恢复正确安装后正常运行并验证撤权。失败替代测试只验证该程序失败，不声称识别任意恶意替代品。

源码冻结后，宿主all-targets专项17.191秒、默认完整`check_m1`161.866秒、原生SQLCipher完整计划123.548秒均退出0。默认完整未设置`RUST_TEST_THREADS`覆盖，456Rust功能＋1doc、56SDK-Web、155Python、空宿主／四CLI／102Markdown通过；原生407常规、原供钥／关闭故障／4SIGKILL／真实文件增长拒绝和10件产物通过。原历史默认并行及受控串行失败保持原日期、源码和结论，当前一次通过不关闭其因果。

正式Cargo debug产物去除调试信息后，worker为2858024B，原宿主为4114096B，小约30.5%；Mach-O `__TEXT`为1966080B对2588672B，小约24%。这是每次计算所启动映像的体积变化，不代表总安装体积、RSS或稳定启动速度按相同比例改善。

同一源码和Release worker沿现有工具分别跑standard／stress／60秒soak，三组退出0、非预期错误和父期限超时均零。下表为**终态**延迟，包含相应到达计划等待；不能用服务阶段的较低数替代。每组仅一次，不构成稳定统计或业务吞吐承诺。

| 负载 | 执行成功／明确准入拒绝 | 终态p99／max（ms） |
| --- | --- | --- |
| 常规小调用，并发4 | 128／0 | 8.859／8.891 |
| 常规小调用，并发8 | 256／0 | 21.659／22.906 |
| 常规100次／秒，3秒 | 300／0 | 42.358／62.252 |
| 过载小调用，并发32 | 1024／0 | 106.054／189.838 |
| 持续100次／秒，60秒 | 5994／6 | 28.597／142.345 |

准入拒绝单独计数，不能计作执行成功或隐藏为丢失；原超限输入、异常及VM超时场景仍按明确错误并验证恢复。三组250ms采样的可见进程树RSS峰值分别18144／18704／7488KiB，采样可能漏掉短worker且重复计算共享页，包含测试父进程，不证明产品RSS、泄漏或低配资格。持续父RSS首／末五样本中位数2512／3200KiB，仅为本次60秒观察。此性能通路是内存Host票据→worker→action→提交，未包含TLS／SQLCipher／压缩；未重跑当前Release事件服务或双浏览器，不取得全链路20ms资格。

有界启动调查中，原45项启动和迁移测试未改代码即通过；正确mode的42次对照及40次候选入口观察未达1秒期限。新文件首次执行较紧接同文件第二次慢，是有限加载／传输观察；固定顺序、小样本和只计字节不解码限制不能证明历史唯一根因或稳定提速。初次PID返回值误算、早采样干预、错mode及内外报告名碰撞均保留；本机Apple手册／SDK说明采样和加载行为的观察限度，不据此归因特定系统服务。完整逐次源／命令／日志、正式产物和最终证据见`.cache/m2-worker-startup/validation-reviewed.json`与`audit-reviewed.json`；同任务复核不是独立安全审计，M2-1交付单元的剩余产品门槛见[当前进度](../progress.md)。

## 本轮范围

- `crates/ekdys-executor/`：有界帧、严格请求/响应、取消句柄、Unix 非阻塞监督和直接子进程所有权。
- `apps/ekdys-cli/src/terminal/execution.rs`：本地CLI执行适配，从当前宿主安装目录定位专用worker并交统一执行器启动；不处理子进程请求或VM。
- `apps/ekdys-worker/src/main.rs`：独立`ekdys-worker`的无参数入口；`invocation.rs`保持唯一有界请求、固定VM限制与响应实现，进程资源适配单独维护于`invocation/limits.rs`。
- `apps/ekdys-cli/tests/worker_process.rs`：通过实际专用worker验证 JS、错误、无环境 API、状态隔离和返回后撤权，并核对宿主拒绝旧内部入口。
- `crates/ekdys-executor/tests/`：公开协议边界及标准库 Python 故障夹具，测试进程异常、背压、期限、取消、清理和恢复。

仅使用合成数据及本地匿名 OS 通道，不建立网络连接、不存储应用机密数据。测试的临时 PID 元数据由测试夹具独占并在结束时清理，不是业务存储。

## 重现入口

依赖与环境准备沿用 [基础实现](local-host.md#环境与重现)，新增 crate 没有新增第三方依赖版本。故障夹具使用本机 Python 3 的绝对解释器路径，子进程清空环境后不依赖 PATH 查找它。

```sh
python3 -m scripts.checks.workspace
CARGO_HOME="$PWD/.cache/cargo" cargo test --locked --offline -p ekdys-executor
CARGO_HOME="$PWD/.cache/cargo" cargo build --locked --offline -p ekdys-cli -p ekdys-worker --bins
CARGO_HOME="$PWD/.cache/cargo" cargo run --locked --offline -p ekdys-cli -- fixture tests/fixtures/plugins/probe-js
CARGO_HOME="$PWD/.cache/cargo" cargo run --locked --offline -p ekdys-cli -- fixture tests/fixtures/plugins/probe-ts
```

TS包先由`npm --prefix sdk/ts test`生成探针；统一检查入口按此顺序执行。fixture与widget-fixture均显式接收包目录；当前部署须将ekdys-cli与ekdys-worker放在同一受保护安装目录，宿主按current_exe父目录及平台可执行后缀定位专用worker，不依赖源码目录、PATH或调用cwd。交互命令仍为`run tests/fixtures/plugins/probe-js`，只在明确许可后执行；worker无额外参数，仅接原匿名通道协议，无Host、权限记录或批准接口，旧--m1-worker入口已删除。下文旧报告中的js/ts选择器仅表示当时接口，已被当前显式路径替换，不保留运行兼容分支。

## 所有权与拒绝行为

父进程的 `WorkerProcess` 独占直接子进程和父通道；构建 Command 的子端句柄在 spawn 后立即释放，避免父进程自身保留子端而阻断 EOF。子端退出关闭传输，父端按完整帧、EOF、成功退出和最终控制检查接受结果；其余终态执行关闭、终止及回收。没有管道读写线程，不存在等待辅助线程退出的无界 join。

取消是受信调用方持有的单调标志，不传递给 JS。父端截止从校验/编码/启动前计时；非阻塞泵每轮检查取消/期限并有界推进，空闲时让出 CPU。发生回收失败时报告 `worker_cleanup_failed`，析构再兜底尝试，不虚报已经回收。

worker 只能返回计算结果。宿主在调用前取得票据，返回后按最终 action 重新核验；独立进程、成功退出或 `kind=ok` 都不能替代授权。协议错误及 worker 诊断使用静态错误，不输出源码、payload 或异常正文。

## 当前验证范围

2026-11-02，在本机 macOS ARM64、Rust/Cargo 1.87.0、Python 3.13 和原 SDK 开发环境执行 `python3 -m scripts.checks.workspace`，最终退出码 0。

| 检查 | 实际结果 |
| --- | --- |
| Rust 格式 / Clippy | workspace 格式检查、全部 targets 的 Clippy（`-D warnings`）通过 |
| 核心 | 18 项测试通过，含授权、票据/借用校验、严格 manifest/JSON、确定性到期、容量回收及 1,024 轮启停/撤权/卸载重装 |
| executor 协议与编码 | 6 项通过：精确帧边界、部分编码失败、单帧/EOF、类型/字段、长度预检查、转义后的逻辑预算、输出/flush 失败及脱敏 |
| executor 监督 | 10 项通过：正常、背压、不读请求、挂起、非零退出、预/执行中取消、取消竞争、期限、回收与失败恢复 |
| 宿主 | 12 项控制面/CLI 测试和 7 项实际 worker 集成测试通过；覆盖 JS、VM 异常/OOM/超时、无 ambient API、隔离状态、错误码一致性、严格请求、原始 action 边界、非 UTF-8 参数拒绝及返回后撤权 |
| VM | 原 15 项测试通过，含所有权释放和极端执行路径 |
| SDK / 探针 | 类型检查、空宿主及实际经 worker 的 JS/编译后 TS 探针通过；完整 SDK 计数见 [事件记录](events.md) |
| 检查/压测工具清理 | 真实清理 8 项 Python 回归通过，核验正常/非零退出后遗留后代会报错、命令超时、SIGTERM 及检查入口 SIGINT 下的进程组清理与直接子进程回收，并验证新命令恢复，ResourceWarning 作为错误；发生器回归及统一完整计数见 [事件记录](events.md) |
| 文档 | 57 份 Markdown 的必需文件、支持的内联链接/图片和锚点通过 |

表内基础/worker 范围 Rust 功能测试 68 项；当前 workspace 总数及最新事件/浏览器结果见 [事件记录](events.md)。真实清理 8 项通过，浏览器工具/发生器回归及统一完整计数见事件记录。一个显式 ignored 的 Release [性能入口](performance.md) 单独执行，不计入功能测试通过数；doc-tests 通过。多场景样例与测试项分别计数，不把每类故障或每轮生命周期都算成独立测试。

锁定离线 Release 构建、空宿主、`fixture js|ts` 以及新增 `component-fixture js|ts` 均通过；当前单一可执行文件大小及限制只在 [组件记录](widgets.md#功能与所有权验证) 维护，不作为最终产品体积或其他平台结果。

直接子进程回收使用测试 PID 元数据和 `kill -0` 核对：取消前存活探测成功，回收后探测失败；成功和宿主截止路径也检查 PID 已不存在。观察仅覆盖本轮直接子进程，不证明进程树隔离或不可重用 PID 的全局证明。协议/监督路径另经只读交叉审查，未发现当前范围的阻断问题；不是独立安全审计。

本轮生产代码只增加窄协议、Unix 监督适配及内部 worker 接入，没有进程池、常驻服务、异步框架或新第三方依赖版本；故障模式全部留在测试夹具。锁文件新增本地 crate 关系，外部包版本保持原值。

## 契约交叉评审

2026-11-03 的 E-CONTRACT-01 评审对照协议、Unix 监督、内部 worker、VM 和实际调用方修订并复核了契约。补明既有阶段顺序后，该受限开发契约登记为 Reviewed；该次评审没有修改生产代码或重跑测试。其源码/产物摘要与既有日志见 [基础评审记录](local-host.md#契约交叉评审)，后续诊断增量单独记录于下节。

| 评审项 | 实际范围与结论 |
| --- | --- |
| 提供方与调用方 | `ekdys-executor` 的公开入口/协议/Unix监督、宿主内部 worker、`ekdys-runtime`；调用方包括 CLI action、组件、事件 `Engine::new` 的受信计算适配及直接性能场景，各自负责最终授权和提交 |
| 发现与处置 | 明确启动后的交换结果暂存→清理→最终取消/期限检查→返回顺序；清理失败、取消、期限可依各自阶段覆盖交换结果，不误写为所有入口阶段的全局错误排序 |
| 协议及所有权 | 请求/响应各单帧加 EOF，长度先受限，传输/逻辑预算分开；父端同时推进非阻塞读写。完整响应、EOF、成功退出和最终控制检查共同成立才接受；调用独占直接 Child/通道，显式收尾与析构兜底共用责任 |
| 测试核对 | 协议/监督、Python 故障 worker、真实宿主 worker 集成，以及 VM 预算/异步拒绝/资源释放测试内容；覆盖背压、挂起、非法响应、退出/取消/期限与恢复，本轮为静态核对 |

历史 64 KiB、并发 4 的一次 `worker_deadline_exceeded` 仍未定位，继续阻止该参考正常负载稳定通过的结论。契约允许期限到达后明确拒绝，本次未发现其被错误接受、绕过授权或遗漏直接子进程回收的证据；评审不关闭性能失败，也不承诺全部合法调用在一秒内完成。Reviewed 不表示完整 OS 沙箱、所有 Unix 平台、硬实时、生产 API 冻结或独立安全审计通过。

## 宿主期限进度诊断

2026-11-03，本轮针对历史 64 KiB、并发 4 的未定位宿主超时，补齐下一次失败所需的最小进度证据。静态错误码与私有 worker 线协议不变，Rust 未发布的 `DeadlineExceeded` 变体直接携带固定大小的 `DeadlineReport`；没有旧的无报告超时分支。准确字段与观察含义只维护于 [契约](../../contracts/host/worker.md#宿主期限诊断)。

| 设计维度 | 本轮处理与限制 |
| --- | --- |
| 诊断准确性 | 记录首次父端检查位置、传输进度及累计时间，spawn前后采样用于区分准备/启动调用/启动后的耗时；清理后的再次到期保留首次报告。OS通道接受字节不等于worker已读取，spawn返回不等于脚本就绪，完整帧不等于结果合法；不从这些字段单独推断根因 |
| 失败优先级 | 显式清理失败仍先返回；最终取消仍优先于期限；其余成功接受条件和静态错误码保持。VM 超时/主动取消不伪造宿主期限报告，不把诊断信息作为授权或成功证据 |
| 所有权与隔离 | 调用独占进度；返回报告只含可复制数值/枚举，不持有正文、Host/VM、通道、Child 或 PID。宿主CLI/组件及事件运行期的公开响应照常使用静态码，受信基准收集有界详细报告；事件启动诊断保留报告至主入口，见下文，[运行期诊断](events.md#运行期失败与宿主期限诊断)按应用/扩展范围保存最近完整错误供受信metrics读取，没有新增脚本或网络接口 |
| 成本与边界 | 复用现有监督状态、检查与轮询；仅spawn前后增加两次单调时钟采样，正常循环不增加时钟读取、换算或报告写入，总耗时只在期限错误分支换算。无新增线程/依赖，每调用固定大小元数据。基准采集仍最多八份详细样本，其余只累加最多五类阶段计数；正常调用不取得诊断锁，不给全部成功样本附大报告 |
| 可替换性 | 协议、VM、Host 授权及宿主代码只按原静态码处理失败；受信性能调用方提取报告后仍经过同一执行/最终提交路径。状态没有全局缓存，不因错误跨调用继承 |

既有旧实现运行新增操作链，完成四种故障的拒绝/回收/恢复后因缺少报告退出 101，日志 `.cache/worker-deadline-progress-red.log`。修复后 `deadline_progress_survives_cleanup_and_new_calls_recover` 通过：正常→未读请求/读完挂起/响应后挂起/响应 EOF 后进程挂起→宿主期限拒绝→PID 回收→新正常调用，逐项核对真实进度，报告没有被收尾改写成 `after_cleanup`。额外基准回归核对采集阶段的八样本上限、全部失败计数、standard 硬失败、VM 超时不误报宿主期限，以及旧诊断不能污染下一次真实授权调用。

诊断功能完成时已核对实现、实际调用方、失败优先级、资源所有权与测试；随后同日整理时，另行交叉复核首次报告保留、EOF/退出分离、最终控制检查及基准采集边界，未发现阻断缺陷或值得增加抽象的清理项。静态审查不解释历史偶发超时。诊断切片当时workspace非网络Rust 131项通过、18项net::tests过滤、1项性能忽略；格式、全targets Clippy、58份文档、workspace Release及基准编译通过，日志见`.cache/worker-deadline-validation.json`。当前workspace计数及工作树摘要统一见 [进度台账](../history/evidence.md#当前证据与未验证)，故障worker仍经真实监督回归执行；不把旧验证改写为当前全检。

诊断切片的事件驱动源码摘要为 `68a7afcd38637bea9c13842c1cd4c743c735314470a987284ee4819a2fa17b7c`，worker基准源码摘要为 `49e43fde8377cadf03a387f07f4f946974d94ca99862dd6f46310c669694a9f5`，二者覆盖的文件集合不同。当时宿主Release为1,791,504字节，SHA256 `64de7d3025b91fe5152df0c7d312bb70c50ccf4f2578c4c3b4332bbd9b1a9bd4`；事件Release为2,088,720字节，SHA256 `05d8e32c1ce2163e49b3712d2e655fcf62808e08c1a60009e4904eac77086d07`。宿主比前轮增加16,512字节，仅记录链接后产物差异，不将其当成运行时内存或速度结论。当前工作树摘要统一见 [进度台账](../history/evidence.md#当前证据与未验证)，不继续将这里的历史源码摘要称为最新。

Release 常规三轮测量在沙箱内读取 `sysctl hw.model` 时非零退出，随后沙箱外执行请求被用户拒绝，未开始负载；没有改为绕过硬件采样运行同一负载。standard/stress/soak 的新增成本证据因此未取得，不能声称性能不变或历史超时已解决。已有性能报告保持原版本，当前真实网络/浏览器验证也继续保留缺口；具体限制见 [性能记录](performance.md#宿主期限诊断与测量限制)。

2026-11-03，记录读写授权切片的最终workspace又出现5项startup期限失败，原报告无法区分预算主要耗在spawn还是启动后。本次直接扩展唯一DeadlineReport及原采样路径，未保留旧报告分支；字段语义、null/零、毫秒取整/饱和与同步spawn的限制只维护于worker契约。私有两项测试不sleep，覆盖spawn前期限、取消优先和换算边界；原四种真实故障旅程继续完成拒绝、直接worker回收与新调用恢复，再核对十字段和时点顺序。旧生产同一旅程实际以7字段对10字段失败，退出101，属于行为红测。

本次默认并行workspace **181项非网络功能＋1项文档测试通过**，包含startup5项，未复现历史启动失败；不能据此称根因已找到或问题已修复。定向执行器18项已包含其中，不重复累加。精确命令、静态/构建结果、当前源码/产物摘要及限制见`.cache/worker-timing/validation.json`与[进度台账](../history/evidence.md#当前证据与未验证)。复核范围包括时点、错误优先级、所有权及诊断预算，测试未独立复跑。

## 剩余门槛

当前事件启动路径已用[固定错误值](startup-files.md#启动worker期限的明确诊断)保留报告至唯一stderr出口，真实STOP故障/回收/诊断断管/新启动恢复已有红绿；本次只扩展执行器时间观测，原错误优先级保持。历史默认并行startup间歇失败仍开放，不与64KiB/并发4问题合并归因，当前回归范围见进度。

- 仍以当前用户启动，没有 OS 权限限制、文件/网络系统调用沙箱、进程 RSS 配额或子孙树回收资格；不开放第三方不可信插件。
- 宿主期限/取消能独立拒绝和终止直接 worker，但不保证 OS 启动、调度、wait 或内核状态的硬实时上界；机制不是 SLA。
- 逐调用进程有启动与内存成本，当前合成负载的常规/极限及 60 秒持续调用已测，见 [性能基线](performance.md)；暂不引入池化，生产负载、真实长会话、全局并发准入及业务预算仍未验收。
- 环境清空与 cwd 固定不代表隔离了本机用户权限、动态加载器或已失陷终端；生产身份与签名/更新仍待契约。
- F-03 仅增加局部组合证据；F-01/F-02 的客户端领域组件交付、iOS/原生/Web 执行及身份密钥可见性仍待验证。下一轮范围以 [事件通路](../roadmap.md#第一方事件通路) 为准，先用受限组合检验事件、SDK 与浏览器适配；正式客户端交付/信任和聊天前置门槛继续保留。
