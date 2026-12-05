# M1 启动配置校验与恢复

更新：2026-11-05；当前macOS ARM64与固定Rust/Cargo1.99.1，历史切片保留各自1.87.0等实际环境，项目缓存、锁定离线。文件/端口及TLS配置行为维护于[会话契约](../../contracts/host/event-sessions.md)，worker路径及启动诊断维护于[事件契约](../../contracts/host/events.md)，范围与后续验收见[路线图](../roadmap.md#m1参考基线)，实际状态单一登记于 [进度](../progress.md)。配置预检无需执行或监听；执行器累计时间观测及历史间歇失败见[执行器记录](worker.md#宿主期限进度诊断)。各切片保留对应源码/产物证据，项目和SDK保持0.1.0。

## 引导凭据的单向校验值

当前启动输入为私有`credentials.json`签名封套，独立公钥及签名验证规则见[M2引导记录](../m2/bootstrap.md)，启动还强制核对[独立当前配置摘要](../m2/configuration-pin.md)；验签后的payload包含严格管理员绑定及明确主体ID、可用校验值或[显式null撤销](../m2/credential-revocation.md)的`subjects`，管理员启动证明见[M2控制认证](../m2/control-auth.md)，完整字段、唯一性、ID规范及旧`credentialHashes`拒绝见[会话契约](../../contracts/host/event-sessions.md)。2026-11-05取得单向校验机制证据，2026-11-06 M2将位置身份替换为显式绑定；下文历史报告保留当时身份，没有旧格式运行入口。

原始凭据仍为安全随机32字节、编码成64位小写hex的引导令牌。每个校验值为`SHA-256(UTF-8("Ekdys bootstrap credential") || 0x00 || ASCII(引导令牌))`，不是先把令牌hex解码再计算。`BootstrapConfiguration`严格验源/解析并拆分owner，业务`BootstrapCredentials`拥有凭据及摘要算法，Config只接收已验证的该类型，随后转移给唯一会话表；运行期长期保存32字节摘要而非原始引导令牌。登录提交原始引导令牌，服务端计算同样摘要并作恒时比较；摘要自身不能作为登录凭据。另行颁发的会话token仍由原会话表持有，不因本改动自动变成摘要。撤销仍在同一会话锁中移除目标校验值、撤销当前会话并发布原关闭信号，不增加第二份撤销状态。

测试工具仅在内存保留本次合成令牌，并通过受监督匿名管道签名后向私有文件写非秘密主体ID、摘要绑定及签名封套；令牌仅交给既有登录表单或HTTPS处理，不进入参数、环境、配置文件或报告。`create_credentials_file`从首次写入前即以0600创建同目录临时文件，完整写入后原子替换；写入或替换失败保留原文件并清理临时文件，失败时不启动服务，后续新配置仍可恢复。这不是断电耐久性或正式供给协议。无新增第三方包或版本，仅增加事件服务对已锁定ring0.17.14的直接依赖边，使用其标准SHA-256；不增加数据库依赖或发布版本。高熵随机令牌的单向校验不适用于人类口令，不能据此替代口令KDF或正式账户体系。

校验值不是加密，也不关闭RF-02的秘密保管要求。文件仍受原1,024字节、普通文件、私有权限及有界打开检查约束：读取可能支持离线猜测，替换可改变允许登录者，完整性仍属于受信启动边界。原始令牌在获准登录时仍会经过内存、浏览器及HTTPS请求缓冲，不承诺清零全部系统副本。TLS私钥PEM仍是权限保护的可读私钥文件，正式平台供钥/恢复、跨重启撤销及全链路静态秘密保护继续开放。

本轮实际完整`python3 -m scripts.checks.workspace`退出0：249项Rust功能＋1doc、54项SDK/Web、73项Python通过，5项原设计忽略、网络零过滤，格式/严格all-targets Clippy、类型、debug构建、四个TS/JS CLI探针及69篇文档通过。新增4项Rust旅程已含于总数：两项校验值逻辑及独立撤销/新owner恢复、真实TLS下两份摘要登录401且原会话/期限保持、撤销原令牌后拒绝且另一主体重登，以及CLI配置拒绝/修正旅程中的8类畸形输入。新增3项Python供给旅程也已含于73项，覆盖0600首写、摘要文件不含原始令牌、写入/替换失败保留旧配置与新供给恢复。

证据位于`.cache/credential-hashes/full-m1-complete.log`及同名JSON；首次全量因旧数组恢复夹具遗漏而失败，修正为恢复原文件快照，后一次格式检查失败亦保留于`full-m1.log`/`full-m1-final.log`，均不是生产缺陷红测。现有核心78个源码文件、工具链和全部74个锁定包版本保持，依赖图仅增加事件服务的既有ring直接依赖边；Release构建退出0，外部计时10.208秒，见`release.log`及同名JSON。下文历史红绿与计数仍属于当时源码，当前运行示例已切换为新文件语义。

同一Release实际运行双独立Zen1.24b上下文，证书校验开启；错误CA、主机名与过期证书均拒绝，认证/连接/双主体会话撤销及权限撤销后重新同意、显式启用恢复均完成，正常停机成功。60秒16/s的soak中offered/started/accepted/memory_accepted/peer_observed各960，未知、重复、协议错误及已接受未观察均0；p99为17.5ms，采样峰RSS8000KiB、平均单核CPU2.283%，但最大133.5ms超过100ms门槛，严格整体失败，`browser-soak.json`退出1、未超时。负载后新操作字段为null，该阶段未执行，不能写作恢复通过；`browser-soak.log`保留完整原始报告。没有放宽门槛或用重跑结果覆盖首次失败，不能由本次峰值推断引导摘要改动造成长尾，原期限与尾延迟问题继续开放。资源仅含服务端/可见worker，不含浏览器；源码/产物及最终汇总见[进度E-CREDENTIAL-HASH-01](../progress.md)。

## 启动确认结束后不再继续初始化

2026-11-04，分区审查发现启动入口将扩展确认的`None`与`Some(false)`合并：应用已批准后，扩展任一项尚未确认就读到EOF，会被当作拒绝扩展，继续初始化应用worker。首次应用EOF则被误报为明确拒绝。修复在两个调用点显式区分完整批准、完整拒绝与输入结束；已观察到空EOF即正常结束启动，完整应用拒绝仍报`application_consent_denied`，扩展全部确认完成且含拒绝时才省略扩展并继续。精确规则见[事件契约](../../contracts/host/events.md)。

早退发生在worker路径固定、Engine/Host、队列、listener与后台owner创建前，已准备Config和已准入包随作用域释放；展示用manifest克隆后移到确认完整后。原`request_startup_consent`与有界输入解析不变，没有新增状态、接口、依赖、线程、轮询或取消框架。残行EOF、坏编码、超限和输出/I/O故障继续传播原错误；全部确认已完成后尚未读取的EOF不追溯改变同意，不承诺输入关闭与执行原子化。

扩展原迁移旅程为19次真实CLI：正常完整同意→包缺失/篡改与完整拒绝→首次应用及扩展三处空EOF→此前已有deny再遇EOF→残行/坏UTF-8/满预算拒绝→仅应用完整同意→新进程重新完整批准。七种EOF均核对退出0、stderr空、提示次数、无worker/pwd marker与无ready；三种输入错误保持`control_truncated`、`invalid_control`、`control_too_large`及退出1。测试复用含空格/单引号的独立部署/cwd、原唯一ChildOwner和5秒监督，先回收所有直接CLI及临时文件，再统一断言。

修改生产前，同一最终测试实际退出101：七种EOF均不符合新边界，首次误报拒绝，另外六种实际启动worker。原始日志`relocation-red-with-input-errors.log`、准确旧源码`red-source-final/`及摘要`red-final.json`保留于`.cache/startup-consent-eof/`，早期16次尝试的红记录也未覆盖。修复后同一测试源码逐字保持，19次尝试全部通过，见`relocation-green.log`；完整启动目标11项也通过，见`startup.log`，定向旅程已包含、不重复计数。可执行入口及最终静态/构建/文档检查、199文件基线与完整差异统一见同目录`validation.json`。

通过既有 CLI 流程复现了问题，并对修复进行了交叉复核。本旅程到达执行阶段的分支使用原exit7 worker，全部在`Net::bind`前结束，生成证书仅写普通临时文件；本轮无TCP监听、真实TLS/浏览器或负载。恢复验证只取得新启动能进入预定worker阶段，不是服务就绪、低配性能或历史间歇超时修复；RF-01–03与M1整体出口继续开放。

## 无副作用的配置预检

2026-11-04，为本机优先的参考部署准备增加实际CLI入口（以下为当日历史命令；当前包含检查点及可选包组合的格式见[会话契约](../../contracts/host/event-sessions.md)）：

```sh
target/release/ekdys-server --check-config CERT_PEM KEY_PEM CREDENTIALS_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_CONFIGURATION_HASH
```

三路径分别指向操作者提供的证书、私钥和凭据文件；复用正常启动唯一的端口→凭据→`Config::load`顺序及原文件/权限/大小/TLS配对校验，成功仅输出`config_ok`并退出0。它不读取stdin、不请求同意、不加载包、不构造Host/Engine、不执行worker、不创建监听或线程；Config在返回时析构。正常启动仍独立重读启动文件并逐项请求同意，不缓存或继承预检结果。`--help`和未知模式/参数数量在环境、文件前处理；输出写入/刷新失败沿原`control_io`及退出1，诊断失败不回退stdout。

生产只改app的模式选择与原Config准备后的返回点，没有第二条配置校验链、预检配置类型或依赖。启动测试沿唯一ChildOwner及原5秒/输出预算；预检时刻意保留未关闭且无数据的stdin写端，防止误入同意读取被EOF掩盖。新增三条真实CLI旅程：正常→非法端口及八种凭据/TLS故障→修正→正常模式仍需四次同意并进入exit7 worker→新预检；删除启动文件且端口非法时help/未知模式/错误参数仍先处理→恢复；成功/错误诊断断管→明确失败→恢复。所有正常模式尝试在Net::bind之前以预定worker错误结束，预检无网络。

旧app配同一新测试实际3项失败，`.cache/lifecycle-recovery/config-red.log`退出101；修复后定向3项通过。最终获准的同命令workspace为221项功能＋1项文档测试通过，包含startup10项及14项真实网络，0过滤、1项独立性能忽略。首次沙箱内workspace在OpenSSL准备阶段有14项网络失败并中断，原日志保留；外部重跑通过不删除该记录。格式、all-targets Clippy `-D warnings`及锁定离线Release通过；当前源码、完整差异、全部命令/日志和构建物摘要见`.cache/lifecycle-recovery/validation.json`及[进度](../history/evidence.md#当前证据与未验证)。

内部复核覆盖入口职责、错误顺序及资源边界。配置成功只代表本次启动文件可解析，不证明客户端信任、端口可用、worker可执行、正式身份、供钥恢复或Linux／NAS部署资格。本轮真实浏览器与严格性能失败见[事件记录](events.md#本机真实通路的严格验证)，预检及当前startup通过均不关闭历史期限和长尾问题，无新增依赖或版本变更。

## 启动测试的有界输出与回收

2026-11-04，修复测试监督器先等直接CLI退出、再用wait_with_output无期限读取的缺口：其他进程只要仍持输出写端，原5秒期限就不再约束等待。旧实现用直接shell退出、有限6秒后代保留输出的真实故障，实际6.03秒后返回且timed_out=false；全部输出关闭后才报告断言失败，日志`.cache/startup-output/red.log`及原测试快照保留，没有用编译错误冒充行为红测。

唯一ChildOwner与捕获职责迁入私有`tests/startup/supervision.rs`，原finish_child和断管构造不保留。stdout/stderr父端使用非阻塞匿名UnixStream，同一线程每轮各读取一个固定小块，再复核进程和同一期限；直接child退出与两路EOF都完成才正常返回。每路预算统一为8192/1024原始字节，精确上限允许，最多额外读取一个探测字节后明确拒绝；不把超额正文存入Vec，也不等待超额writer主动关闭。

Command在spawn成功后立即释放其输出写端，捕获EOF不受父进程自身副本阻挡。正常结果、超时或读错/超量均先关闭两个reader，再显式回收唯一直接child；清理失败优先报告，Drop只作展开兜底。没有reader线程、阻塞输出join、共享注册表或按裸PID/PGID发组信号；原CLI5秒/OpenSSL10秒观察期限从finish调用开始，默认并行保持，不承诺spawn及OS终止/wait的硬时限。测试自有writer也由独立直接ChildOwner回收，不能据此宣称任意子孙树回收。

故障与恢复旅程、最终命令及当前摘要统一见[进度](../history/evidence.md#当前证据与未验证)和`.cache/startup-output/validation.json`；当前改动仅为测试监督实现，生产宿主、协议、权限、SDK及依赖不变。它消除的是输出收集缺口，不解释或关闭历史worker启动超时、64KiB/并发4期限或事件长尾问题。

## 启动worker期限的明确诊断

上一切片的默认并行startup曾在有效路径观察到`worker_deadline_exceeded`，后续通过仍未定位原因。本轮只读复核执行器的期限起点、交换/最终检查优先级、Command子端释放及直接child的关闭/kill/wait，未确认超时根因。已确认的信息缺口是Engine将`ExecutorError`直接压成静态码，丢弃已有`DeadlineReport`，因此真实启动失败无法保留观察位置。

新增受限`ServerError`，私有拥有静态码与可选固定报告，没有资源owner、正文、共享槽、回调、Mutex或历史缓存。只有宿主期限错误转换会附带报告；静态错误、VM期限、取消及回收失败不伪造报告。Evaluation、构造及私有apply保留错误值，启动路径经app交main；该轮运行期dispatch/control/扩展轮询与收尾仍显式取code，未改变网络、管理和metrics。后续[运行期诊断](events.md#运行期失败与宿主期限诊断)在原响应边界取code前保存完整配对错误，当前形状以[事件契约](../../contracts/host/events.md)为准。执行器、worker协议及其1秒期限/错误优先级未改，旧直接丢弃启动报告的转换已替换，不保留双轨实现。

main仍唯一取得stderr锁，私有write_diagnostic借用Write输出原错误首行；有报告时再写`worker_deadline `及按[worker契约](../../contracts/host/worker.md#宿主期限诊断)定义的单行JSON，最后flush。当前报告含父端累计时间和spawn边界，正常成功不输出；任一写入/刷新失败仍返回ExitCode1，保持无stdout回退和正常作用域析构。formatter测试位于私有diagnostic_tests.rs，未增加公开测试接口。错误报告没有路径/PID/环境/凭据/插件正文，也不表示授权、成功或OS根因。

新增真实CLI旅程共4次：原exit7 worker→同一路径worker写合成marker/PID后内建`kill -STOP $$`→宿主期限拒绝并回收→相同故障且stderr读端断开→恢复exit7新启动。STOP不忙循环、不创建子孙，沿原1秒生产/5秒测试期限及默认并行；所有尝试在Net::bind前结束。每次启动先删除旧marker及PID；测试先用`kill -0`自身作工具正控，再保存故障worker是否存在的原始观察，必要救援也不能把原存在改写为通过。异常Drop仅兜底，直接worker仍由生产执行器独占回收。全部4次CLI、两次worker不存在、新启动恢复和目录清理先完成，再做报告断言。

当时旧生产红测`.cache/startup-deadline/red.log`退出101，准确失败于缺少第二行报告；此前回收/恢复/目录、原错误首行及退出断言已通过。当时最终startup源码与red-startup.rs逐字相同，定向green.log的1项/4次CLI通过并验证七字段；当前测试已随累计时间观测扩展为十字段，早期记录对应当时的源码。私有回归继续核验其他错误不伪造报告、输出各位置断写/flush失败及新输出恢复；最大报告仍受原1024字节预算约束。

| 此前启动报告切片检查 | 实际结果与日志 |
| --- | --- |
| 旧红/定向绿 | red.log退出101，准确缺少第二行；green.log的1项/4次CLI通过，当时测试与red-startup.rs相同 |
| 最终workspace | rust.log：166项非网络功能＋1项文档测试通过，0失败；18项net过滤、1项性能忽略。默认并行startup5项/38次CLI已包含，定向不重复累加 |
| 静态/构建 | format.log、clippy.log、release.log：workspace格式、all-targets Clippy `-D warnings`、锁定离线Release通过。集成时两次测试类型/冗余转换失败已修正，原日志保留为clippy-integration-failure及failure-2，不隐藏失败记录 |
| 文档/摘要 | 66份文档检查与源码/日志/产物SHA统一见`.cache/startup-deadline-validation.json`及同目录docs.log/results.json |

STOP 测试在旧实现上复现了故障（此后协作服务返回 429）。迁移调用方并分离测试后，依据冻结的源码完成后续验证。已核对期限、所有权、错误传播、formatter 和 STOP guard，未发现阻断问题。核对重置数组后，撤回有关 PID 残留的判断。属于任务协作而非独立安全审计，事件/会话仍Draft。

当前Release宿主1,808,288字节、SHA256 `4eaa8574ddd7137611187447f1979a6f439c446ad535c22f4099b93693e7d6de`保持；事件2,105,680字节、SHA256 `c64c12aaa68ce523fcc3c43603cc8cb4abfa4e43f13b6e9707ff8f5341858957`，相对前产物增加400字节，仅标识构建物。六包/允许名单、SDK/Web/Python、依赖锁及executor源码保持；未重跑未变SDK/Web/Python功能。

该受控STOP故障验证诊断链路，不能证明已复现或修复上一轮间歇启动超时；历史64KiB/并发4超时及事件p99失败分别保持开放。真实TCP/TLS、浏览器、性能及外部官方研究未执行，不从功能回归或产物大小推出低配资格。返回错误值包含固定元数据，没有新增常驻资源，但没有本轮CPU/RSS/延迟成本测量。外层监督清理返回False不等同完整OS级FD/进程树审计；直接worker有正控支持的存在性负观察，仍无完整子孙树或硬实时资格。未引入依赖、线程、自动重试或版本变更，M1继续。

## TLS配置先于同意和执行

原入口先读凭据、请求四项能力同意并执行Engine初始化worker，随后才由Net::bind读取证书/私钥及构造TLS配置。无效启动文件因此在已有执行后才暴露，worker自身失败还会遮住TLS配置错误。新实现将已有加载职责移到Config::load：凭据guard→证书读取→私钥读取→原TLS解析→清理原始key_bytes→传播结果。Config私有拥有port、ServerConfig和credentials，不保留路径、文件句柄或第二份原始输入，不提供Clone；Net::bind消费它，只建立listener与运行状态，删除旧公开路径字段及bind内读取/解析。CLI在凭据校验后、包准入/同意/worker前加载，未增加预检后重读的分支、线程或依赖。

准备失败立即返回原TLS静态码；之后同意拒绝或Engine失败自动释放就绪配置，此时无listener。成功后同一ServerConfig移入Shared的Arc。加载完成后原文件变动不改变本次配置；此点由私有无路径类型及唯一消费点静态复核，未以不产生实际消费的测试冒充动态证据。客户端仍负责真实CA/主机名/期限校验，配置准备不代替握手或服务就绪。当时沿用fill(0)清理应用缓冲；当前实现以独立作用域的Zeroizing在TLS解析结果传播前擦除原始私钥缓冲，仍不承诺清除密码库／OS全部副本，见[数据保护](../../security/data-protection.md)。

启动测试统一生成本地合成P-256证书/钥，0700临时目录、0600启动文件，生成后删除中间文件；OpenSSL与CLI复用私有ChildOwner，分别10秒/5秒监督直接child及适用的输出EOF，当前实现见[有界输出与回收](#启动测试的有界输出与回收)。外层180秒命令监督及自有进程组清理仍保留，不把它当成产品子孙树或OS硬期限保证。worker只写合成marker和pwd后exit7，所有启动在Net::bind前结束，无TCP监听、TLS握手或浏览器。

新增一条7次CLI旅程：有效启动文件→缺失证书→坏证书→坏私钥→过宽私钥权限→不匹配密钥→恢复原启动文件。原有端口14次、输出7次、路径6次均复用该夹具；新流程先回收全部7次子进程、清理启动文件和目录，再断言。旧生产真实红测退出101：正常/恢复两轮的worker_exited、四次同意及marker先通过，首故障缺失证书实际worker_exited，预期tls_file_unavailable；后四故障已执行/回收但未走到其业务断言。实际红源码另存，未重造快照。

| 检查 | 实际结果与日志 |
| --- | --- |
| 旧红/定向绿 | `.cache/tls-preflight-red.log`退出101；`.cache/tls-preflight-green.log`新旅程1项/7次CLI通过。红源码`tls-preflight-red-startup.rs`与最终测试字节相同 |
| 一次完整startup失败 | `.cache/tls-preflight-startup.log`四项均在有效路径观察worker_deadline_exceeded而非worker_exited，实际21次CLI；不能计目标34次，也不能推导每次都超时 |
| 功能对照与临时诊断 | `.cache/tls-startup/baseline-startup.log`仅恢复旧app/net、保持同测试及默认并行：3旧项通过，新项在缺失证书处红。临时静态DeadlineReport诊断运行4项通过，未触发报告；临时engine/test源均已恢复。两项均有独立JSON和源码摘要，不是修复证明 |
| 最终未插桩workspace | `.cache/tls-startup/rust.log`：163项非网络功能＋1项文档测试通过、0失败；18项net过滤、1项独立性能忽略。包含最终startup4项/34次CLI，定向不再累加 |
| 静态/构建/文档 | workspace fmt、all-targets Clippy `-D warnings`、锁定离线Release及66份文档通过；日志位于`.cache/tls-startup/`，完整命令/摘要见`.cache/tls-startup-validation.json` |

并行startup曾出现的1秒worker期限失败仍未定位；TLS准备发生在executor建立期限之前，现有源码审查未发现Config保留线程/文件句柄或跨spawn借用。旧/新对照和后续通过不足以排除新顺序组合影响，也不支持CPU、调度或TLS归因。未调整期限、并行度、断言，不加锁或自动重试；临时诊断没有再次触发，故没有失败阶段报告。本项单独保留，不能与历史64KiB/并发4超时视为同一根因，最终绿测不关闭它。

回归覆盖启动夹具。复核包括解析和消费的位置、失败时的释放顺序，以及原失败证据。属于同一任务协作，不是独立安全审计；事件/会话契约仍Draft。115份轮前源码/配置仅app、net与startup测试三处变化，六包/名单及依赖保持。Release宿主1,808,288字节、SHA256 `4eaa8574ddd7137611187447f1979a6f439c446ad535c22f4099b93693e7d6de`保持；事件2,105,280字节、SHA256 `99c936421ffcfe78bc548ddd5cb94350d7f044422892ad0907078d76d25dc832`，较上一产物少80字节，仅标识构建物，不是性能结果。

未重跑未变SDK/Web/Python功能，没有真实网络、浏览器、性能、外部研究或其他平台验证；原文件竞态/ACL/owner/祖先路径及I/O期限边界保持。当前启动间歇失败、历史worker/事件性能失败、正式身份/供钥/存储/恢复/隔离和M1出口继续开放。自有版本0.1.0，本次仅在本地验证。

## worker可执行文件的相对路径

2026-11-03，确认事件CLI传入`./worker`时，原Engine将其原样捕获给Command，但executor会先把子进程工作目录设为`/`，当前macOS相对程序路径因此按错误基准解析。绝对路径可启动同一文件，相对路径却报`worker_spawn`；原入口夹具均用绝对路径，没有覆盖此流程。

受信`app.rs`入口拥有worker执行配置并组装evaluator闭包，在创建Engine前唯一调用标准库`std::path::absolute`，捕获固定文件路径供应用和扩展后续调用复用。Engine只接收执行闭包，executor继续清环境并设工作目录`/`；不增加路径包装类型、公共配置框架、字段、线程或逐次查找。裸文件名按调用目录下文件解释，不搜索PATH；空路径或相对基准无法取得返回既有`worker_spawn`，目标缺失/不可执行仍由实际spawn报告。当前顺序为参数/端口、凭据、TLS准备、包准入及四次同意，再固定路径并进入Engine期限/包形状检查和授权/初始化；原路径错误优先级保持。组装职责与验证见[事件记录](events.md#执行能力的受信组装与权限恢复)。

启动夹具复用唯一`run_with_worker`监督器，由默认入口传原绝对路径，新旅程单独指定每个CLI的cwd与worker，不修改测试进程全局cwd。目录含空格/单引号；合成worker只用shell内建命令写启动及`pwd` marker后exit7。新旅程完整收集6次结果：绝对路径→`./worker`→裸文件名→缺失目标→空路径→修正为`./worker`的新启动。四次有效启动均完成原四次同意并到达`worker_exited`，实际pwd为`/`；两次拒绝均为`worker_spawn`且无两类marker。所有CLI先wait回收、夹具删除并确认不存在，再执行本旅程业务断言；仍使用原5秒直接CLI监督及Drop兜底，不宣称任意进程树或OS硬期限。marker证明执行及实际cwd，直接worker回收继续由原executor和既有监督测试保护。

旧生产实际红测退出101，`.cache/worker-path-red.log`：绝对路径的退出码/worker错误/marker/四次同意断言先通过，首个`./worker`实际`worker_spawn`而非预期`worker_exited`。旧红5次CLI均已执行回收，后续裸名/缺失/恢复的断言尚未到达，不写成旧红已经验证。红测时未另存新增测试源码；最终空路径、文字诊断、pwd及提前目录清理是绿测前补强，未重造红测快照。绿测后只有helper从run_at改为run_with_worker的纯重命名，由最终workspace覆盖。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 新路径旅程 | 1项/6次真实CLI通过，`.cache/worker-path-green.log`；恢复到预定worker失败阶段，无listener或TLS就绪声明 |
| 启动回归 | startup共3项/27次CLI通过，`.cache/worker-path-startup.log`；端口14次、输出7次、路径6次均包含，不重复累加；日志早于最后helper纯重命名 |
| 非网络workspace | 最终162项功能＋1项文档测试通过，0失败；18项net过滤、1项独立性能忽略，`.cache/worker-path-rust.log`；上述定向已包含 |
| 静态/构建/文档 | workspace格式、all-targets Clippy `-D warnings`、锁定离线workspace Release及66份Markdown检查通过，`worker-path-format.log`、`worker-path-clippy.log`、`worker-path-release.log`、`worker-path-docs.log` |

使用启动夹具复现了调用目录缺口，并核对模块职责及本机标准库行为。属于同一任务协作，不是独立安全审计。命令、基线/当前源码、日志、未变依赖/参考包及Release摘要见`.cache/worker-path-validation.json`，执行限制单一维护于 [进度](../history/evidence.md#当前证据与未验证)。路径只在构造时确定一次，未运行性能负载，不能据此声称CPU/RSS、低配或启动性能已达标。

路径确定保留`..`和符号链接的文件系统解析语义，不canonicalize、不检查/固定worker身份，不消除之后的文件替换或权限变化；受信操作者仍负责worker及目录。当前真实取证仅macOS ARM64，不宣称Linux/NAS或其他平台资格。未改SDK/Web/Python、包策略/参考产物、worker协议或依赖，自有版本仍0.1.0；未重跑未变SDK/Web/Python，未运行真实TCP/TLS、浏览器、性能或外部研究。正式存储/供钥恢复/OS隔离、历史worker超时、事件长尾及M1整体出口继续开放。

## 问题与实现

原TLS文件读取先File::open再检查类型。私钥或证书被误配置为命名管道时，打开会等待写端，尚未进入文件类型拒绝；没有连接、worker期限或管理退出机制能终止这一步。凭据读取虽先检查路径项，但随后打开后没有对实际句柄重新核对权限、类型和大小。两处重复实现也使规则不一致：凭据拒绝最终链接，TLS会跟随最终链接。

新增事件服务专用config_file适配，先检查最终路径项，再用既有nix提供的常量与标准库OpenOptions设置O_NONBLOCK/O_NOFOLLOW，打开后对同一File复核，再按上限加一字节读取并检查实际长度。证书与私钥上限65,536字节，凭据上限1,024字节；私有启动文件检查Unix mode的组/其他用户权限。最终链接、目录、FIFO及设备明确拒绝；公开证书仍允许0644。File在成功/失败路径均由同一owner释放，未增加后台资源。

| 模块 | 唯一职责 |
| --- | --- |
| `crates/ekdys-private/src/files.rs` | 受信启动文件的打开、路径与实际句柄校验、有界读取和通用错误；不解析内容、不取得业务权限 |
| `apps/ekdys-server/src/app.rs` | 映射引导校验值文件错误及验证UTF-8，交BootstrapCredentials校验主体与校验值绑定；非法UTF-8取回私有缓冲并清理，I/O故障为file_unavailable |
| `apps/ekdys-server/src/bootstrap/credentials.rs` | 严格解析subjects主体绑定、域分离摘要、恒时匹配与校验值移除；不读取文件、不生成登录令牌或授予业务权限 |
| `apps/ekdys-server/src/net/tls.rs` | 映射TLS文件错误，解析证书/私钥并形成TLS配置；当前由Config::load调用并清理原始私钥缓冲，Net::bind不再读取 |
| 两个内部测试模块 | 拥有合成文件、FIFO及救援线程/句柄，验证拒绝后恢复；没有生产故障开关 |

原两处独立读取实现已删除，没有兼容别名、新权限或公共SDK。复用锁定的nix0.31.3及已有标准库接口，没有新增第三方版本或本轮官方维护/安全公告审计；自有Rust继续禁止unsafe。

## 实际验证

旧生产实际运行FIFO旅程退出101，日志`.cache/startup-file-red.log`。测试先正常加载并保留快照，再用真实FIFO替换；1秒监督观察到读取未返回后，以测试拥有的非阻塞读写句柄唤醒旧reader，join并释放救援句柄、删除FIFO、恢复普通私有文件并重新读取成功，最后才断言等待缺口。红测不会通过遗留等待线程制造假失败。

修复后新增三条完整文件旅程：

- 正常私有文件→FIFO→无需对端即拒绝→线程回收→恢复普通文件，新加载成功、旧快照保持。
- TLS文件精确0/65,536字节及超一、私钥权限/公开证书、缺失/目录/最终链接/设备拒绝，再恢复；祖先目录链接下的普通文件仍可加载，明确保留边界。
- 真实形状的合成凭据→0644权限拒绝/0600恢复→1,024字节合法JSON及超一→非法UTF-8→缺失/目录/最终链接→新凭据恢复，旧快照保持；显式释放夹具后目录不存在。

| 检查 | 实际结果与日志 |
| --- | --- |
| 文件旅程定向 | TLS2项通过，`.cache/startup-file-tls-tests.log`；凭据1项通过，`startup-file-credentials-tests.log` |
| 工作区非网络回归 | 155项功能＋1项文档测试通过，0失败；18项net明确过滤、1项独立性能忽略，`.cache/startup-file-rust.log`；新增3项已包含，不重复累加 |
| 格式/静态/构建 | workspace fmt、all-targets Clippy `-D warnings`与锁定离线workspace Release通过，日志`startup-file-format.log`、`startup-file-clippy.log`、`startup-file-release.log` |
| 实际Release入口 | 8次CLI检查按预期退出1，明确报告FIFO/最终链接/权限/编码错误；恢复普通启动文件后到达证书解析并返回invalid_certificate。所有轮次故意使用非PEM合成测试输入，在创建listener前结束，没有TCP或TLS握手。命令结果见`.cache/startup-file-cli.json`及各`startup-file-cli-*.log` |
| 文档与摘要 | 文档检查见`.cache/startup-file-docs.log`；命令、日志/源码/产物SHA256及未测范围见`.cache/startup-file-validation.json` |

主要命令：

```sh
CARGO_HOME="$PWD/.cache/cargo" cargo test --workspace --locked --offline -- --skip net::tests
CARGO_HOME="$PWD/.cache/cargo" cargo fmt --all -- --check
CARGO_HOME="$PWD/.cache/cargo" cargo clippy --workspace --all-targets --locked --offline -- -D warnings
CARGO_HOME="$PWD/.cache/cargo" cargo build --workspace --release --locked --offline
python3 -m scripts.checks.docs
```

## 审查、产物与限制

回归覆盖 TLS 文件、凭据和三个实际操作流程。复核范围包括共享适配、调用方和平台边界。评审指出非Unix可执行程序在读取前返回control_unsupported，已修正文档；库适配返回Unsupported，TLS包装映射tls_file_unsupported。没有将同一任务的协作审查称为独立安全审计，事件/会话契约仍为Draft。

最终Release宿主1,808,688字节，SHA256 `001ee534c0df312e935e1be82e77adaeeaf52b8bddeacd30720796d22b9310fa`，与包目录修复切片相同；事件程序2,105,536字节，SHA256 `60bca88c71e9806b0ed9a925ca77f24fb9bace1907b17aff4b499aec045ded00`。事件驱动源码摘要为`4d57f4e75ec2087ae5e782e73c6edaccfdc8900c6745234d801f87e2b2e1699a`，worker基准为`869346ce44670e5e2673e3ef6d06007fb04169606214464772107d9c1537d62c`；只调用摘要函数，没有运行工作负载。产物大小与摘要不证明CPU/RSS、延迟、能耗或低配表现。

测试观察了线程join、救援句柄显式释放、夹具清理及重新加载；文件关闭由生产所有权和控制流复核，没有OS级FD计数证据，不把macOS成功unlink当作独立关闭证明。预检加实际句柄复核不冻结普通文件的并发修改/权限变化，不检查owner/ACL，不禁止祖先链接，也不是完整受限根解析或所有文件系统竞态防护；非阻塞open只防止对应FIFO等待，不保证磁盘/NAS文件系统操作硬期限。受信操作者须保护启动文件及祖先目录。

本轮未改SDK/Web/Python工具或参考包，未重跑其测试或改变允许名单；没有运行真实TCP/TLS、浏览器、性能负载、低配设备或其他平台验证，也没有恢复此前受限外部资料研究。正式存储/供钥恢复、完整OS隔离、历史worker超时及事件p99 129.5ms失败仍保持原状态；不能据此关闭F-02/F-04或M1整体出口。本次仅在本地验证。

## 启动端口的明确校验

2026-11-03，仍在相同macOS ARM64/Rust1.87开发环境与当前实现范围。原app在Engine初始化之后读取EKDYS_SERVER_PORT，并将env::var所有错误默认为0：未设置与非法编码混为一类，合法调用方还可能在端口错误暴露前经历凭据读取、四次能力同意和worker执行。本轮将端口解析直接移到参数数量检查后，仅NotPresent默认0，NotUnicode及u16解析错误明确invalid_port；没有独立配置框架、旧分支、新错误码或运行期工作，标准u16的+1等有效语法保持。

新增 `apps/ekdys-server/tests/startup.rs` 的单条真实CLI旅程：缺省、0、+1和65535均到达四次同意与受控worker故障；非法编码/空/非数字/负数/两种溢出/前后空格八种输入先报invalid_port，既无同意提示也无worker marker；非法端口配缺失凭据仍优先端口错误；修正凭据及端口后新进程再次到达worker故障。总共14次子进程运行，逐进程设置环境，不修改全局测试环境。worker脚本仅用shell内建命令写合成marker并exit7，夹具路径含空格/单引号并正确引用；所有轮次在Net::bind前结束，非PEM测试输入作为额外防线，不验证绑定或TLS。

旧生产真实红测退出101，`.cache/startup-port-red.log`：非Unicode值预期invalid_port，实际先执行worker并返回worker_exited，前三个合法值已通过。该失败证明启动顺序错误；红测没有执行到后面的缺失凭据/清理等断言，也没有观察到实际端口绑定，不能将源码的默认为0分支写成已实测随机端口。最终新增的+1、缺失凭据优先级和显式目录删除观察由绿测验证。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 真实CLI旅程 | 1项通过，14次子进程检查包含其中；`.cache/startup-port-tests.log` |
| 工作区 | 156项非网络功能＋1项文档测试通过，0失败；18项net过滤、1项性能忽略，`.cache/startup-port-rust.log`；新增1项不重复累加 |
| 静态与构建 | workspace格式、all-targets Clippy `-D warnings`及锁定离线Release通过，`startup-port-format.log`、`startup-port-clippy.log`、`startup-port-release.log` |
| 文档与产物 | 文档结果、命令、日志/源码/产物SHA256及未测范围见`.cache/startup-port-validation.json`；文档原日志`startup-port-docs.log` |

当前测试owner的5秒观察期限覆盖直接CLI退出及输出EOF，stdout/stderr在收集时执行固定预算，具体见[有界输出与回收](#启动测试的有界输出与回收)；必要时终止并wait直接CLI，异常Drop兜底，fixture释放后检查目录不存在。直接worker回收仍由原executor独占；marker不单独证明回收，历史端口测试中的长度断言只覆盖当时的采集预算。

通过实际 CLI 复现原问题，并核对契约、调用顺序与测试资源所有权，未发现阻断问题。core/runtime与actor/queue审查没有发现值得新增实现的确认缺陷，没有为扩大改动而增加抽象。仅涉及启动配置，不新增依赖、线程、格式或自有版本；旧文件切片的数字/摘要仍属于其原工作树，SDK/Web/Python及参考包未改未重跑。真实网络、浏览器、性能、低配及其他平台仍未验证；正式存储/恢复/隔离和历史worker超时、事件p99失败继续开放。
