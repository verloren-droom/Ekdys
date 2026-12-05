# M1 第一方加密事件服务记录

> 本报告记录所列日期与参考环境的实际验证结果，保留原负载、失败及证据身份。当前实现与待验项见[进度](../progress.md)，可运行的检查入口见[验证规范](../verification.md)；本报告不构成安装客户端或其他目标的验收。

日期：2026-11-05；macOS ARM64，各切片按记录的源码/产物取证。这是[路线EV-01–EV-05及分层成本/受保护负载切片](../roadmap.md#第一方事件通路)的实现和验证记录，数值/协议分别由受限Reviewed的[会话](../../contracts/host/event-sessions.md)、[事件](../../contracts/host/events.md)与[聊天内存](../../../tests/fixtures/plugins/chat-ts/README.md)契约维护，技术取舍见[ADR-0009](../../decisions/0009-event-service.md)。以下只报告已执行范围；局部契约评审与参考预算通过不等于完整业务或产品验收。

正文与历史记录中的命令、包、路径、环境变量和类型名称统一按当前职责规范化，便于阅读与复用；历史日期、计数及结果保持原值，实际当时命令、源码及产物身份以不可修改的`.cache`原始证据为准，不能据此声称当前源码已重跑同一检查。

最新[聊天完整容量与事件契约评审](#聊天完整容量与事件契约评审)修复合法512字节转义正文尚未达到16条就被拒绝的问题，事件与聊天内存契约完成受限Reviewed。此前[执行阶段关联](#本轮持续负载与执行阶段关联)107ms、[JSON字节预算计数](#json字节预算的计数检查)112ms及[引导凭据校验值](startup-files.md#引导凭据的单向校验值)133.5ms等报告保留原身份，不以单次差值宣称收益。2026-11-05，历史未复现项列为暂挂观察，本批未重测；有根因/修复/回归证据的项移出当前待办，当前新失败继续处理。下文各节数值、Draft或审批拒绝属于当时切片，当前状态和最新负载结果统一见[进度](../progress.md)。

当前[受信管理与双Web恢复](#受信管理与双web恢复)补齐status/双主体撤销的真实组合，并收紧正常回环门槛；常规p99为18.5ms、持续为24.5ms，见下文。[Unix出站队列的及时唤醒](#unix出站队列的及时唤醒)已消除确认的固定读取等待；此前[本机真实通路的严格验证](#本机真实通路的严格验证)的103.5ms失败及更早间歇问题继续保留。[输入重建的等待状态与工具停机终态](#输入重建的等待状态与工具停机终态)、[受信管理状态查询](#受信管理状态查询)、[逐项扩展批准](#扩展权限的逐项重新批准)、[应用保态批准](#应用权限的重新批准与保态恢复)和[会话撤销](#受信管理的会话撤销)分别保持各自职责。已有模块作为当前基础实现持续维护，测试按实际使用中的正常、失败、失效与恢复流程组织；待实现能力及缺失证据继续单独登记。各报告只适用其源码/产物，不外推到其他版本或完整M1资格。

## JSON字节预算的计数检查

2026-11-05，移除事件热路径中仅为计算字节长度而生成的三份临时JSON字符串。私有`engine/json_budget.rs`统一检查状态16,384字节、view12,288字节及事件payload2,048字节；继续调用同一`serde_json::to_writer`紧凑序列化，写入器只持剩余预算，先以`checked_sub`检查本批字节，超限立即失败。恰好预算仍允许，包含结构符号、转义及UTF-8；view仍先完成字段校验与数值规范化再计数。旧`to_string().len()`分支直接替换，无正文缓存、通用序列化接口或新依赖。

输出检查的短路顺序、原静态错误码及最终授权/连接复核和唯一提交点保持；TLS、worker期限/取消/回收、队列及资源预算没有变化。该整理减少计数过程中的临时明文副本，不宣称消除应用、浏览器或OS的所有内存副本。

同进程Release局部对照覆盖小状态、恰好上限、超一字节状态、带转义payload及16项view，七轮交替旧/新顺序。五类检查的单次中位耗时分别为旧337.6/7694.5/7661.1/4508.4/22940.7ns、新60.2/6844.7/6895.8/1560.1/8535.4ns；完整样本见`.cache/json-budget/serialization-measure.log`。这是固定合成Value的序列化检查测量，不含网络、VM、worker、加解密或RSS，也没有实际分配计数；不能据此推导整条消息通路的提升或133.5ms长尾根因。

一条新增Engine旅程覆盖含转义、UTF-8和数值的state/payload恰好预算提交，再分别超一字节拒绝；组合坏输出核对state→view→payload的原错误优先级，失败保持状态/视图/修订及空队列，重复请求拒绝、新请求修正恢复，最后真实撤权后不再执行。既有数值规范化view旅程扩展为12,288字节允许→多一字节拒绝保态→修正恢复。两者已包含在完整`check_m1.py`的250项Rust功能＋1doc中，5原忽略、0网络过滤；54项SDK/Web、73项Python、格式/严格all-targets Clippy/类型/debug、四CLI探针及69份文档通过，执行见`.cache/json-budget/full-m1.log`及同名JSON。锁定离线workspace Release退出0、无告警，外部计时9.610秒。

同一Release实际运行双独立Zen1.24b上下文，未跳过证书校验，错误CA/主机名/过期证书均拒绝；认证、连接、两主体会话撤销及权限恢复旅程完成，正常停机成功。60秒16/s的offered/started/accepted/memory_accepted/peer_observed各960，未知、重复、协议错误和已接受未观察均0；p99为16.5ms，采样峰RSS8048KiB、平均单核CPU2.284%，但最大112ms超过原100ms门槛，严格整体失败，退出1、未超时。负载后新操作为null、未执行。资源不含浏览器且250ms采样可能漏掉短命worker；这次观测不能与前轮单次17.5/133.5ms相减后称为优化收益，长尾尚未解决，未放宽门槛或用重跑结果覆盖首次失败。

复核范围包括 JSON 预算、业务操作和实际测试结果。237文件基线、源码/产物及最终汇总见`.cache/json-budget/validation.json`，完整浏览器原始报告为`browser-soak.log`；历史故障、RF-01–03与M1出口继续开放。

## 执行能力的受信组装与权限恢复

2026-11-04，进一步收紧模块分层与接口边界。该批具体worker路径、Command、当时内部参数及1秒期限由受信`app.rs`组装；当前改为显式专用ekdys-worker路径和无额外参数入口，原1秒期限保持；Engine不再知道可执行文件路径，也不选择执行后端。现有`Arc<Evaluation>`升级为受信组装接口，生产与测试统一使用唯一`Engine::new`构造入口，删除被替代构造；没有新增trait、注册表、crate或依赖。授权/输出校验、状态提交及在途扩展取消/join仍由Engine独占，执行器继续负责通道和直接子进程回收。

路径确定仍在包准入和能力同意后、Engine期限/包形状检查前；相对路径、裸文件名、空路径错误、固定工作目录及完整ServerError/期限报告按[事件契约](../../contracts/host/events.md)保持。真实启动旅程复用原绝对/相对/裸名/缺失/空值/修正后恢复，不为文件移动增加镜像测试。

为支持路径迁移，删除两个Rust运行入口的编译时源码目录定位和浏览器固定安装路径。host的fixture/widget-fixture显式接收PACKAGE_DIR，先完整准入再校验原合成角色，错误角色在自动批准前以fixture_package_mismatch拒绝；event正常启动显式接收应用及可选扩展目录，给出但坏包必须失败，省略扩展不加载/提示。旧语言选择器、旧事件四参数和固定浏览器默认位置全部移除，调用工具及当前说明同批切换；浏览器--browser按调用cwd固定并在启动资源前检查文件/执行权限。开发工具按自身__file__派生仓库资料，测试构建夹具定位和Unix执行根目录策略各有明确用途，不充当固定部署目录。

新增两条实际迁移旅程：host复制并改名二进制及四份准入包，在含空格/单引号的新目录和独立cwd执行四类JS/TS流程，错误角色/缺失/修正后恢复，共9次；event复制二进制、应用和扩展，另一cwd显式相对路径验证正常、缺包、改源码拒绝、拒绝同意、省略扩展及恢复，共8次，均在原受控worker故障处终结，不创建listener。两者先回收直接child和临时目录再做业务断言，捕获共用同一5秒期限及8KiB/1KiB字节预算，不声称任意后代树或完整服务部署资格。host旧生产在新迁移旅程以旧usage拒绝显式路径，红日志保留但当时测试源码未单独冻结；最终实际迁移测试随workspace通过。

新增真实stdin与双Web的组合旅程，覆盖应用停用后重新批准，以及扩展订阅、读取、调用逐项撤权/拒绝/重授/显式启动。工具的approve只接受四种固定命令和显式bool，从当前受信manifest取得ID、能力、scope、用途，完整核对900秒提示后才发送yes/deny；坏提示不确认，由原owner回收进程与管道。双方观察新消息ID并复核执行/提交计数，兼容16项列表滚动；撤权期间两次输入须被正常接受，扩展提交/失败/丢弃及业务拒绝都不增长。末尾显式停用扩展，保持后续负载前提。新增浏览器旅程仍待真实执行，不能将工具实现和管道回归写成Web验收；范围不含等待新900秒许可到期或确定性迟到worker输出。

独立复核发现reader的str.strip会抹去原始提示的前导ASCII空格或尾随NBSP，使精确审批退化为规范化后比较。新增真实管道旅程在旧reader上两种情况均未拒绝，修复后只移除LF及其紧邻的可选CR，其余内容保持原值；合法CRLF仍计两个原始字节并按原边界接受。提示损坏、reader终态及新owner恢复继续复用原单通道，不增加兼容分支或第二份审批状态。

| 检查 | 本轮实际结果 |
| --- | --- |
| Rust适用功能与文档 | 最终workspace使用`--skip net::tests`，221功能＋1doc通过，含11项真实事件CLI启动及host迁移旅程；16项真实网络过滤、1性能忽略 |
| SDK/Web与静态/构建 | 类型及54项SDK/Web逻辑通过；fmt、all-targets Clippy `-D warnings`、锁定离线debug/Release与66 Markdown通过 |
| Python规则与最终管道 | 最终22项探针/观察器/CLI规则通过，含帮助/错误配置无资源、合法配置继续及裸浏览器路径定位；最终6项控制/reader集中4项通过，另2项在closed/incomplete收尾共4个error，因沙箱禁止原ps进程组检查；全量Python未通过 |
| 原始空白红绿 | 旧strip版本1旅程的两类提示均未拒绝，实际2 failures；LF-only中间单项绿及最终支持CRLF版本的同旅程通过，快照分别保留，不混用版本 |
| 完整TLS/浏览器/负载 | 完整入口16项TLS在OpenSSL写`/dev/stdout`阶段被沙箱拒绝；同套沙箱外重跑请求被拒绝。新增真实双Web旅程、standard/stress/soak未运行，上一轮通过不赋予当前产物资格 |
| 发布产物与依赖 | 最终空宿主Release1,808,528字节、事件服务2,122,672字节，与本轮基线大小相同但SHA已变；无新依赖/线程/常驻资源，自有0.1.0及参考包策略保持，不据包体推导运行性能 |

初次格式检查及app测试隐式借用生产PathBuf导入的编译失败均已修正，后续适用检查覆盖；OpenSSL受限由同参数诊断明确为`Can't open /dev/stdout for writing, Operation not permitted`，未改证书校验或测试门槛。真实测试覆盖事件模块、工具管道和显式包路径。交叉复核发现的两项工具验收缺口均已修正。完整源码、差异、日志、产物身份和执行限制见`.cache/architecture-boundary/validation.json`；当前状态以[进度](../progress.md)为准。

## WS空分片的入站资源保护

2026-11-04，分区复查授权/精确包/内存保护、Engine/actor/扩展以及网络/会话实现，确认一项资源保护设计缺口：原32/s只计算完整文本或控制消息，16KiB帧/消息大小只限制payload；空的未结束文本帧加连续空continuation既不形成完整消息，也不增加payload，可持续占用TLS解密和WS解析。原停机、会话期限与撤销仍可中断；不是越权、无限内存增长或已经证明的跨主体饥饿。其他分区未确认新的高置信实现缺陷，不为凑数增加抽象或改写有效边界。

### 最小修复与所有权

原Prefixed读取适配增加每连接固定1秒256KiB的WS明文字节预算，含帧头、掩码、控制和空分片；仅已验证head.end之前的HTTP字节豁免，原预读后缀与后续TLS明文共用一个计数。预算与原32/s完整消息、16KiB帧/消息上限并行，不保证32条最大消息可在一秒全部接受。读前限制剩余量加一个探测字节，成功返回后按当前单调时间归窗；恰好用满仍可空闲，空slice/EOF/原I/O错误不误判或刷新窗口。实际超额批不交WS parser，私有失败标记只使本连接终止；外层明确input_byte_rate_limit，专属inbound_byte_rate_rejected计一次，原connection_failed仍记录连接终态。

不增加parser、线程、锁、队列、依赖或第二份资源owner。Lease、出站队列与连接线程沿原职责清理；没有新网络路由或授权能力。字节预算限制TLS解密后交给WS解析层的数据，不计TLS内部控制/密文，不是CPU硬配额，固定窗口边缘仍可有相邻窗口突发；原25ms底层等待也不是整次rustls读取的CPU期限。具体数值为当前第一方参考预算，低配与正式业务仍待取证，见[会话契约](../../contracts/host/event-sessions.md)。

### 真实红绿与回归

新增真实TLS旅程先完成正常文本分片/空片和两主体交换，再发送有界空分片，要求无需撤销或停机便收到Disconnected。发送者最多1MiB、2秒、单次写250ms，主测试在停止发送者前观察服务端终态，再显式join；客户端EOF不能冒充保护。旧生产在1.08秒观察后实际失败，日志.cache/worker-readiness/inbound-red.log；新实现同一旅程0.37秒通过。绿测同时确认专属拒绝和connection_failed各1、无额外完整Input、原Lease/出站Receiver已释放、另一主体继续、同一有效Cookie新连接恢复，最后正常关闭并join网络owner。

原连续分片撤销旅程保留，总发送量限制64KiB，并在50ms处先确认连接仍存活再实际重登撤销。两次完整检查暴露原测试消费Connect时只保留close、提前丢掉唯一outbound Sender，连接因队列Disconnected正常退役；总量减小仍复现，不能归因为字节限额抢先触发。最终测试持有Sender至真实撤销，核对对应Disconnected、旧Sender拒发，再复用原exchange_and_close验证新连接往返与正常收尾；定向所有权修复通过。发送者有界并显式join，线程panic不能静默丢弃。7项私有预算测试覆盖头/后缀跨读、恰满额后空闲/额外1B、原始EOF/错误、成功读取跨窗及失败不可恢复。浏览器工具同批更新严格network字段，正常负载/消息限流stress均要求本字节保护增量为零，不能以另一边界先触发冒充原stress通过；回归同时覆盖这项判断。

核对读取预算、真实 TLS 调用、发送者收尾及错误终态。本次增量在所列范围内为 Reviewed，会话整体仍为 Draft。三代理还完成其上述分区只读审查，同一任务协作，不是独立安全审计。实际最终检查/源码和产物见.cache/worker-readiness/validation.json。

### 最终检查与真实负载

最终完整检查见m1-complete.log：235项Rust功能＋1doc、54项SDK/Web及类型、54项Python（ResourceWarning作错误）、fmt、all-targets Clippy、debug构建和CLI/组件真实闭环通过；66份文档在最后同步后另行检查。旧红、两次撤销测试的Sender所有权失败及其修复全部保留；新生产没有靠放宽限额取得通过。

最终Release空宿主1,808,528字节及SHA-256与原基线完全一致；事件服务2,122,672字节，比原产物增加112字节。Cargo.toml、Cargo.lock、executor生产和包策略精确匹配原基线，67个外部包与自有0.1.0未变。最终源码摘要43aefc417a686e38297ac0fe3ee1b45c4c4365b369461c489a469fb3e31cad84，同一Release串行执行：

| 报告 | 实际业务记账 | 计划→对端p50 / p95 / p99 / max | 采样峰RSS / 平均单核CPU | 判定 |
| --- | --- | --- | --- | --- |
| browser-final-standard-report.json | 16/s×10s，160计划/启动/接受/提交/观察，未知/重复/非预期保护零；1006条前置UI另列 | 10.5 / 15.5 / 16.5 / 47.5ms | 8304KiB / 2.055% | 25/100ms及原资源门槛通过 |
| browser-final-soak-report.json | 16/s×60s，960全启动/接受/提交/观察，未知/重复/非预期保护零；7条前置UI另列 | 10 / 14.5 / 20 / 50.5ms | 8208KiB / 2.445% | 相同严格门槛通过 |
| browser-final-stress-report.json | 256/s×5s，1280计划、198启动、147接受/提交/观察、51已发未知、1082未启动，无重复/已接受未观察；消息限流6次，字节保护/其它保护/满队零 | 过载p99/max303.156/306.34375ms，仅观察 | 4848KiB / 2.134% | 原消息保护/记账/恢复预期通过，正常延迟预算不适用 |

三轮均另完成认证5条、连接故障5条、管理6条，以及三种证书拒绝、负载后显式新操作与正常停机。正常负载不因新增字节预算触发保护；过载仍按原消息数防线明确关闭并保留未知，不自动重放。资源只含服务端/可见worker，250ms采样可能漏短时峰值且不含浏览器。60秒不等于长期、低配/高在线或跨机器资格；最终通过不抹去候选、旧对照及历史期限/尾延迟失败，也不能把小样本差异称为性能提升。

### 执行器候选与未通过结果

本轮曾将执行器无进展1ms休眠候选替换为socket就绪等待，严格standard160次全接受/观察且无未知/重复，但p99/max54/145ms超25/100ms门槛，报告browser-standard-report.json。冻结旧源码和旧Release对照也p99失败：29.5/49.5ms；两者各一次，不足证明候选改善或导致长尾，不能把failure重跑成绿色。本轮撤回该候选生产、直接依赖和helper测试，当前执行器生产及整个Cargo依赖图精确恢复原基线；不保留未经验证的优化分支。仍保留分片响应完整往返/回收/恢复、EOF后活worker的取消扩展，以及成功退出不能替代响应EOF的期限/新交换旅程。

修改前worker standard×3在读取硬件信息时即被沙箱拒绝，未开始负载；同命令提权及官方依赖在线查询均未获批准，未换方式绕过，记录permission-results.json。初次旧Release副本未保留可执行位，服务未启动；修正副本权限后才取得前述实际对照，原哈希不变。候选228功能＋1doc及其Release/报告仅对应当时冻结的候选源码，最终实现另行验证；初次私有测试的路径/EOF假设错误也原样保存，不称缺陷红。历史worker期限和事件长尾继续开放。

## 受信管理与双Web恢复

2026-11-04，沿已有status及revoke session 1/2补齐真实stdin、生产会话/连接和双浏览器的整链验证。`scripts/check_server_browser.py`的control、metrics和status共用唯一私有单行请求路径，保留原二进制管道、4KiB行预算、唯一reader和明确失败。status严格拒绝损坏JSON、重复/缺失/额外字段与错误类型；流终态仍原值传播，不伪装成形状错误。

组合旅程单独位于`scripts/server_management_check.py`，通过传入的原页面发送/登录动作使用真实服务，不循环导入、不创建第二条管理通道。正常双向输入后比较status前后的业务执行/提交、扩展与dispatch/fanout指标及页面节点；分别撤销主体1/2，观察目标失效、另一端原输入节点/草稿保持和新操作成功。旧Cookie只放局部内存，固定回环TLS探针正常校验CA与localhost，在共用3秒预算、最多8192字节内验证合法WSS升级实际401，取得头部即关闭，不打印凭据。目标显式重登后，新WSS成功取得当前快照并继续更大的请求号；六条旅程消息在两页精确一次，accepted增量严格为6、rejected不变，未发送草稿不得提交。

管理成功只表示撤销已发布；目标实际断线、旧Cookie拒绝和同主体新WSS成功分别证明其各自行为，不能由此声称旧线程已join。最终服务端退出/reader/进程组回收继续由原shutdown/close负责；没有新增生产接口、线程、依赖、权限或业务插件。

### 严格回环门槛与真实结果

正常回环负载要求零丢失、零重复、零错误，并满足延迟预算。本轮工具将standard/soak的计划发送→对端观察p99从100ms收紧至25ms，并增加全部观察样本的最大值100ms；排程迟到仍计入，正常计划全启动/接受/提交/观察、未知/拒绝/重复/断连/非预期错误/保护/满队均零继续是硬条件。过载和故障注入按各自预期独立验收，不用预期401或故障断连伪造正常负载错误。新门槛不是网络包级零丢包测量或业务SLA。

真实双浏览器先执行原100ms p99预算的管理组合，1006条UI＋认证5/连接5/管理6，常规160全到达、p99 17ms，报告`.cache/session-management/browser-standard-report.json`；该报告保持原身份。用户补充后只改变工具门槛与回归，未改Rust执行或网络防线；同一Release串行执行以下两轮，三轮均正常停机及显式新操作恢复：

| 当前门槛下的报告 | 正常负载 | p50 / p95 / p99 / max | 采样峰RSS / 平均单核CPU | 判定 |
| --- | --- | --- | --- | --- |
| browser-strict-standard-report.json | 16/s×10s，160计划/启动/接受/提交/观察，1006条前置UI及认证5/连接5/管理6分列 | 7.5 / 10.5 / 18.5 / 51ms | 5456KiB / 1.807% | 原资源预算及新延迟门槛通过 |
| browser-strict-soak-report.json | 16/s×60s，960计划/启动/接受/提交/观察，7条前置UI及认证5/连接5/管理6分列 | 9.5 / 14 / 24.5 / 53.5ms | 8304KiB / 2.3% | 原资源预算及新延迟门槛通过 |

两轮未知/重复/拒绝/未启动/已接受未观察、正常负载断连及保护/满队均零，三种证书拒绝和两个主体管理旅程通过。持续p99距25ms门槛只有0.5ms余量，不能据此称性能余量充足；60秒不等于长期稳定。资源仅服务端与可见worker，采样可能遗漏短时峰值，不含浏览器。严格两轮源码摘要均为`eec3ced30fac4eba4c3034de44c1eed1e82cd25dc198f4493e427f17e4a6d8fb`，服务端/worker摘要与前轮出站通知产物相同；本轮没有修改Rust、依赖、六包策略或自有0.1.0版本，也未重跑Rust全量、stress或worker/组件六轮性能。上一轮225功能＋1doc只保留其原身份，不能累计成本轮执行。

工具新增真实pipe旅程覆盖有效status→坏JSON/重复/缺失/额外字段/类型拒绝→同管道恢复→正常退出，以及reader损坏/EOF原错误→资源回收→新进程恢复。有限观察器夹具覆盖401头部即释放、错误状态/截断/超限/超时失败后新观察恢复；未覆盖真实 TLS。新增延迟旅程证明160个样本中仅一个301ms长尾时p99仍1ms，但max必须失败；持续26ms、缺失/非法max及矛盾统计均失败。最终Python54项（ResourceWarning作为错误）、SDK/Web54项及类型、66份文档检查通过，debug锁定离线workspace构建通过；没有Rust源码改动，不重跑原225功能＋1doc。适用检查和精确源码差异见`.cache/session-management/validation.json`；沙箱端口绑定/进程查询失败保留，获准后同测试执行，不把环境失败称行为红测。

### 当前优化方向

严格standard的application_execution平均6180.625µs，dispatch平均6256.106µs，前者约98.8%，二者嵌套不可相加；初次管理报告分别6252.788/6320.788µs，双端fanout12.938µs、actor驻留13.281µs、出站驻留30.337µs、每数据帧写20.812µs。当前主要已测成本在整个evaluator，不足以拆分spawn、fresh VM、源码执行和退出/1ms轮询等待各自贡献；下一性能切片优先拆清这些成本，保留隔离、授权/最终提交、期限、取消和进程回收后再评估局部替换。5ms监听/actor周期唤醒和仅测JSON长度的临时分配是待测候选；没有证据先改无锁队列或引入常驻worker池。

核对了状态解析、独立管理流程、延迟观测和管道测试。前次缺失的汇总依据冻结的 208 份文件补齐，沿用当时的测试结果。同一任务协作，不是独立安全审计。历史worker期限、129.5/103.5ms长尾、低配/高在线/长稳、真实弱网/中间人、RF-01–RF-03和M1整体出口继续保留；仍需真实逐项重新批准及事件契约评审。

## Unix出站队列的及时唤醒

2026-11-04，先复核上一轮原始长尾样本：最慢请求576计划到对端202.5ms、到发送方结果194.5ms，随后577/578为166/103.5ms；应用执行累计最大值在负载期间增加至186.964ms，但聚合值不能匹配具体请求或确定OS/worker根因。另一个可直接验证的开销是WebSocket在实际网络读取中最多按25ms窗口检查原出站队列；队列的Condvar只服务其Receiver，不能唤醒阻塞TCP读取。本轮仅消除这项等待，不以它解释全部长尾或历史worker超时。

### 实现、所有权与失败

复用既有容量8的唯一出站队列和nix poll，不新增第三方依赖、线程、任务池或第二份消息状态。Unix私有`bounded_notified`沿原构造创建一对非阻塞UnixStream：队列State唯一拥有通知写端，Socket唯一拥有读端。每次成功enqueue在同一state锁中先写一个无正文通知，再提交值/精确计数；Interrupted重试，WouldBlock表示已有唤醒待处理，其余写故障关闭新准入并明确返回原值Disconnected，不增加enqueued。最后Sender主动关闭写端，Receiver仍先pop已入队值、空后Disconnected；Receiver Drop继续在两锁外析构payload，不因通知复制或转移消息所有权。默认actor队列仍只用原Condvar、不创建描述符。

Socket只在rustls实际请求TCP字节时等待TCP和通知；通知到达每次固定最多读64字节，以WouldBlock返回原WS循环，保留rustls明文和tungstenite半帧。每次enqueue都通知，避免“仅空→非空”在每轮8项消费、并发持续补入时丢失后续唤醒。通知EOF同样回到原队列，在连接有效时先消费已有值再观察Disconnected；poll错误/坏描述符/真实通知读取错误明确终止，创建错误为outbound_notification_failed。原25ms停机/撤权检查、会话绝对期限、250ms写预算、每轮8项和限速继续生效，poll前后再次复核失效。非Unix库沿原路径，未取得新平台运行资格。

每个Unix WS增加两个本地描述符和有界内核通知缓冲；数据队列仍只有8项，通知只含常量字节。每次入队多一次非阻塞系统调用，实际读等待多一次poll；旧信号可能引发有限空队列回环，排尽后恢复等待，没有新增忙等线程。该成本必须由本轮资源/负载记录衡量，不能仅据源码宣称零开销或低配达标。

### 真实故障与恢复旅程

新增网络旅程先验证TCP读取→另一个线程实际等读取时入队→原读取被通知打断→出站消费→后续TCP字节→最后Sender关闭仍保留最终值→撤权/到期/停机优先→新连接恢复。用测试专用2秒poll与1秒断言区分通知和旧等待；这是唤醒来源证据，不是生产25ms或硬实时资格。TLS分片旅程同步替换旧“marker留队超过写窗口”的前提：未完成输入时收到出站消息且actor无Input→继续分片超过原写窗口→Ping精确应答→final只交付一次→新正常输入→Close/旧sender拒绝→同Cookie新连接正常。删除旧三次资格循环，不保留已被新功能推翻的积压假设；新旅程不再宣称一次连续read占用整个写窗口。

匿名通知队列旅程覆盖容量8满拒绝、分批排空/重新通知、真实producer逐项补入而队列持续非空、最后Sender的EOF、读端丢失不提交/重复拒绝、Receiver丢弃待发及新队列恢复。另在1MiB/1秒边界内填充实际通知缓冲，确认单字节也WouldBlock后沿公开发送/消费正常提交、满队拒绝；固定64字节有界读取证明通知合并，再取得新通知/EOF/清理及恢复。它不假定OS缓冲大小，不为测试新增生产入口。TCP旅程统一归`net::tests`，匿名 UnixStream 测试只覆盖本地流，实际网络及 TLS 另行验证。

`.cache/outbound-wakeup/wakeup-red.log`首次为PollFlags不实现Default的编译集成失败，修正后`wakeup-red-behavior.log`因沙箱禁止回环bind失败，两者均不是行为红。获准外部同测试`wakeup-red-local.log`在完整操作/回收后实际断言“outbound waited for the TCP timeout: 2.001423292s”失败；红树只禁用Socket新的等待接线、保留新通知/测试结构，该对照只还原旧 TCP 读取行为。定向新接线3项通过；首次完整workspace224功能＋1doc及最终网络分组的224功能＋1doc通过，后续补强的最终统计以[进度](../history/evidence.md#当前证据与未验证)和本轮validation为准。

### 同预算常规负载

本轮实际Release及原浏览器工具执行1000条UI正确性＋standard16/s×10s一次，报告`.cache/outbound-wakeup/browser-standard-report.json`，退出0、passed=true。1006条UI对端观察，另认证5/连接5，未受信CA/错误hostname/过期证书拒绝、实际5秒超时/未知号/迟到帧/无重放、正常停机及负载后新操作通过，全部项目listener继续仅127.0.0.1，无LAN/公网/转发/隧道。

| 同一预算的相邻版本观察 | 上轮lifecycle-recovery | 本轮出站通知 |
| --- | --- | --- |
| 160次常规操作 | 全部接受/对端观察，无未知/重复 | 全部接受/对端观察，无未知/重复 |
| 计划到达至对端p50 / p95 / p99 | 22.5 / 36.5 / 103.5ms，p99失败 | 8.5 / 12.5 / 14ms，100ms预算通过 |
| 出站队列平均驻留 | 17248.702us | 39.008us |
| 采样峰值RSS | 6272KiB | 6448KiB，16384KiB预算通过 |
| 单核平均CPU | 1.809% | 1.972%，10%预算通过 |
| 负载后新操作 | 前置失败未执行，null | 新显式操作成功，true |

这是相邻版本各一次观察；通知修复有行为红绿支持，报告改善不构成统计置信度或此前所有长尾的因果证明。资源只含服务端和可见worker，不含浏览器；250ms采样可能漏短worker、重复共享页，未证明低配/高在线或长期稳定。报告耗时73.548秒；执行源码摘要`cfd15c51e399819b42e9adb3185be80fe7b2c2297cc2f6ea4db436c81b9ee199`、服务端`d7776a64cb3b5b019598181ac0647c02ef7532a91e4b8f4d079cb04786286984`、worker`75866e7aa905ecea4dacf0ec09ab9c54f1d9ec3057ca335d917980f28648f8c4`。浏览器源码快照单独保存，后续补充的测试不计入该报告；完整差异/日志/产物见`.cache/outbound-wakeup/validation.json`。

调度/资源改动另外各执行一次有限stress与soak，沿同一Release、工具和源码快照；`--messages 1`只减少重复UI前置，负载、故障、证书、原预算和恢复不变，1000条UI正确性已由standard覆盖：

| 负载及实际报告 | 结果与适用范围 |
| --- | --- |
| stress：256/s×5秒，browser-stress-report.json | 1280计划、198实际发起、143内存接受/对端观察、55已发未知、1082未启动、显式拒绝0；限速关闭6次，无重复/已接受未观察，生成器/保护/队列检查通过，显式新操作恢复。p99 371.781ms仅观察，原100ms/CPU/RSS预算按既有规则不适用于过载，不能写为1280送达或全部低延迟；峰值6400KiB/单核1.974%，报告47.436秒 |
| soak：16/s×60秒，browser-soak-report.json | 960计划/实际/内存接受/对端观察，未知/未启动/重复/拒绝/已接受未观察均0；p99 19ms、峰值8080KiB、单核2.381%满足原100ms/16384KiB/10%预算，生成器/保护/队列检查及显式新操作恢复通过，报告101.879秒 |

三项报告均退出0且完成正常停机，stress未知如实保留、不自动重放。60秒有限soak不等于小时/天级长稳；通知的内核缓冲、FD总成本和更大连接规模尚未量化。结果只证明本机当前合成负载：没有在实际网络上注入包丢失或中间人攻击，不能由TCP重传或TLS存在外推公网/弱网资格。TLS1.3正常验证CA/主机名/期限，能在信任成立时检测传输篡改，仍可能被阻断；服务器是TLS明文接收方，当前不是E2EE，内存接受也不是持久确认。

验证覆盖 Socket/WS 接线、网络唤醒、通知队列及分片。复核范围包括锁、缓冲和条件编译路径。SDK/Web/Python工具、六包和策略、依赖锁均未改，相关54/47项证据仍归上一轮而非本轮重跑；项目/SDK0.1.0保持，本次仅在本地验证。历史startup期限、64KiB并发期限及129.5/103.5ms失败继续开放，管理CLI/WSS组合、RF-01–RF-03及M1整体出口继续推进。

## 本机真实通路的严格验证

2026-11-04，在本机运行服务端与客户端，其他机器单独验收，见[ADR-0010](../../decisions/0010-m1-reference-environment.md)。服务、TLS故障代理、证书拒绝夹具及浏览器控制通道均仅绑定`127.0.0.1`，应用通过`https://localhost`／WSS访问；无局域网/公网监听、转发或隧道。两个临时独立Zen 1.24b/Gecko profile只使用合成凭据及数据，`accept_insecure_certs=false`；临时CA只进入其独立profile，不修改系统信任。Marionette明文回环仅控制可丢弃测试浏览器，不属于应用通信或正式客户端通路。

本轮命令及所有失败保留于`.cache/lifecycle-recovery/checks.json`和对应日志，外层每条命令独立进程会话、180秒观察及finally收尾；未报告外层超时或存活后代，不据此宣称完整OS进程树/描述符审计。完整命令：

```sh
python3 scripts/check_server_browser.py --server target/release/ekdys-server --worker target/release/ekdys-worker --messages 1000 --profile standard
```

### 真实失败、工具修复与证据边界

首次`browser-standard.log`完成前置UI流程后在认证首个held响应检查失败，未开始负载、未输出完整报告；随后定向认证最初在更早的代理登录超时。新增仅含固定状态码、聚合网络计数差值和代理静态错误的诊断，`auth-diagnostic-counters.log`实际记录`accept_rate_rejected_delta=1`、`tcp_accepted_delta=4`及`network_fixture_forward_failed`，其他所列拒绝/故障计数增量为0。工具自身连续导航HTML/JS/CSS、建立WSS并退出后立刻开始新故障阶段，冲突于原8次/秒接入窗口。现仅在认证/连接代理导航前及首次退出后分开独立阶段；保留服务器限速、3秒扣留观察、页面实际5秒超时及stress条件，不放宽防线。定向认证恢复随后5条对端观察和全部取消/迟到Cookie/收尾断言通过。

第二次完整`browser-final.log`经过认证、连接和负载后，在错误hostname导航遇到WebDriver `unknown error`，同样没有完整报告。定向`certificate-diagnostic.log`在正确CA下访问127.0.0.1取得`insecure certificate`、`about:certerror`与TLS失败增量1、接入拒绝增量0。工具现将hostname负向检查也置于独立接入窗口之后；该次失败没有计数诊断，不能把它的根因写成已证实限速。最终完整报告取得三种证书拒绝证据，前两次失败保留。源码摘要同时补计实际页面`.css`，不再漏掉页面产物。

首次Python全套`python-tests.log`虽然46项/退出0，却有两次后台`ConnectionResetError` traceback，不能称清洁通过。原HTTPServer仅打印异常而未交给主测试。私有测试`_Backend`现唯一拥有listener、线程和每请求终态：按原请求阶段收集异常类型，先关闭请求再发布完成，close先停止/join/关闭后报告未认领错误，重复清理幂等；不保存异常对象、正文或凭据。只有两个明确关联的注入请求允许零帧EOF或等待首帧时精确的连接复位，其他异常必须失败。新增正常→未认领handler故障→主测试收到失败且资源已回收→新backend恢复的真实TLS旅程；最终`python-final.log`47项通过且无traceback/ResourceWarning。旧两次异常与具体注入请求没有逐条关联，不能追溯宣称已证明它们均为预期故障。生产NetworkProxy不改。

### 最终完整报告：常规延迟预算失败

`browser-verified.log`和逐字保存的`browser-standard-report.json`输出完整JSON、退出1，`passed=false`。本轮不通过无修改重复运行取绿，不调整期限/速率/预算。实际结果：

| 范围 | 观察与判断 |
| --- | --- |
| 真实页面正确性 | 对端观察1006条：1000交替输入＋6条草稿/纯文本/刷新/退出重登流程；待确认编辑保留、扩展停用后聊天继续、应用停启及外壳健康断言通过 |
| 认证故障与恢复 | 另5条对端观察；登录超时、主动取消、退出超时、迟到Cookie丢弃及已收登录头后退出清理通过，代理/handler完成join |
| 连接故障与恢复 | 另5条对端观察；首snapshot和matching result分别触发原5秒等待，未知请求号保留；已提交消息重登恰一次且无自动重放；迟到旧snapshot/result实际放行不改变恢复页，代理/handler完成join |
| TLS拒绝与停机 | 不受信CA、错误hostname、过期证书均拒绝，服务正常停机成功 |
| standard有限负载 | 16次/秒×10秒，两主体、扇出2、扩展已停；160开始、160内存接受、160对端观察；拒绝/未知/重复/已接受未观察均0，生成器/保护/队列遥测错误均空 |
| 计划到达至对端观察 | p50 22.5ms、p95 36.5ms、**p99 103.5ms > 100ms，严格失败**；调度迟到p99 5ms，不能由此归因或扣除延迟 |
| 采样资源 | 服务端＋可见worker：空闲RSS4656KiB、峰值6272KiB、结束4624KiB；250ms采样；load＋drain 12.161秒、CPU0.22秒即单核平均1.809%。峰值预算16384KiB、CPU预算10%满足，不能抵消延迟失败 |
| 负载后新操作 | `new_operation_after_load_succeeded=null`；工具因负载失败未运行，不能写为恢复通过 |

报告耗时89.337秒；源码摘要`8baf4b5268a342f60af2909ef289a27427e4821417dbf798412622d0cc20f011`，服务端二进制`2766394917f4f24b634510e44759867a7bed62fbb4a21d8fa19e4e87f1b973fd`，worker二进制`75866e7aa905ecea4dacf0ec09ab9c54f1d9ec3057ca335d917980f28648f8c4`。摘要只标识报告对应实现，文档后续同步不改变该报告身份；完整源码/日志/产物及差异清单见`.cache/lifecycle-recovery/validation.json`。

本轮获准的完整workspace221项功能＋1项文档测试包含14项真实网络回归，0过滤、1项独立性能忽略；SDK类型与54项逻辑、Python47项、格式/Clippy/锁定离线Release通过。首次沙箱内workspace的14项OpenSSL准备失败仍保留为环境失败，不把它写成成功或产品缺陷。资源采样不含浏览器，短命worker可能漏采、共享页可能重复；这不是完整客户端、低配、高在线、stress/soak、Linux／NAS或跨机器资格。

下一步先依据既有分层计数及具体长尾样本做有界定位；执行累计最大值不是同请求时序，不能将嵌套耗时相加或凭聚合值认定OS调度/worker根因。历史5项startup期限、64KiB/并发4 worker期限及事件129.5ms长尾继续开放，本轮103.5ms再次超预算单独保留。预检实现及当前局部通过均不关闭M1整体出口，不提前实现业务插件/UI。

复核覆盖配置预检、启动回归、测试后端终态与工具诊断。已核对文档与证据清单。本地测试只使用回环连接，未增加依赖、调整版本或发布产物。

## 重新授权后的真实验证

2026-11-04，使用原入口完成先前受限的 TLS／浏览器、基准与官方资料核查。管理模块整理后的完整check_m1通过：243项Rust功能＋1doc、54项SDK/Web、60项Python，包含16项真实网络测试；对应Release的双独立Zen1.24b profile通过标准流程及strict standard160/160，零未知/重复/接受未观察，计划发送到对端p99/max15/40.5ms、采样服务端及可见worker峰6944KiB/平均单核2.053%。认证/连接有限等待和迟到响应、双主体会话撤销/401/恢复、应用及扩展subscribe/read/invoke逐项重新批准均真实通过；显式重新批准不自动启用，不重放旧输入。

接入[worker进程资源限制](worker.md#worker-进程资源限制)后的最终Release重新走同一完整浏览器流程，并执行60秒soak960/960：零未知/重复/接受未观察，p99/max15.5/57ms，8336KiB/2.220%，符合原25/100ms及16MiB/10%门槛。负载后新操作、服务端正常退出均通过；不可信CA、错主机名及过期证书继续拒绝，未关闭验证。内存/CPU仅按原服务端＋可见worker采样，不含浏览器，60秒不属于长期或低配资格。最终完整check_m1含245项功能＋1doc、54项SDK/Web和60项Python，无网络过滤；其他具体检查、两产物摘要及原日志见`.cache/worker-resource-limits/validation.json`，整理前一阶段在`.cache/reopened-validation/`和`.cache/engine-management/full-m1.log`。

前一standard的编译来源是已冻结的221文件管理模块版本；浏览器计算源码摘要时另有两个尚未声明mod的私有资源文件正在准备，报告不据此宣称它们已生效。前一产物摘要与`.cache/engine-management/validation.json`一致。最终soak及worker/component各三轮基准使用接入后的稳定源码与新Release，报告和最终清单明确分开；官方12项读取均成功，存储适配结论见[保护记录](protection.md#持久化候选研究与下一步)。本轮不运行stress、高在线、跨机器或长期负载，也不以新通过关闭历史startup、64KiB期限及事件长尾根因。应用服务测试仅使用回环。系统信任配置未变，本批未部署或发布。

## 实现与职责

独立 `apps/ekdys-server` 中，main 只选择入口与报告错误，app 负责配置解析、受信 CLI、线程组装与停止/join，error只定义静态码及可选期限报告的错误值，config_file独占启动文件打开/校验/有界读取，control 负责有界 Unix 输入及 owner EOF 等待；actor 串行持有 Engine，负责当前连接代次、消息路由、结果和快照广播；engine 拥有通用授权/状态/视图/事件及输入声明修订；net 拥有回环 TLS/WSS/会话与连接 I/O；queue 拥有有界队列及准确计数/等待聚合，timing 仅提供固定耗时数值。具体替换点与依赖方向见 [实现位置](../../architecture/overview.md#当前已创建的实现位置)。空宿主无网络依赖；当前使用专用 `ekdys-worker` 和既有父进程监督器，事件入口仍显式接收受信worker路径，不新增常驻JS VM或池。通用实现不导入房间或消息模型。

`tests/fixtures/plugins/chat-ts` 的 TS 应用持有一个合成房间与最后 16 条消息，`autoreply-ts` 是独立可选扩展。事件类型及公开视图校验通过[SDK根入口](../../../sdk/ts/README.md)导出；Rust/TS 共用 `tests/fixtures/event-views.json` 的 **36 组原始 JSON**。Web 对这 36 组解码值核对同一视图规则；两个重复键样例由宿主/SDK 原始文本解析器拒绝，浏览器 JSON.parse 会先折叠键，不宣称原始文本解析完全等价。本地组件的 widgetVersion:1 另有独立有效契约，与事件视图分属不同调用入口；统一正式控件/绑定仍待后续契约，不能把这个增量称完整 UI 框架。

主体权限只由 stdin 受信管理批准，安装不授予；应用一个 handle、扩展 subscribe/read/invoke 三项分别显示目标、用途和 900 秒期限。拒绝扩展时应用可独立启动。扩展独立 lane、最多一个在途和 8 个排队，提交复核插件及应用代次；浏览器连接的吊销与绝对期限在应用最终提交再次复核。

## 事件引擎的管理职责整理

2026-11-04本轮审查未确认新的可达产品缺陷，因此只做有明确职责依据的等价整理：从`engine.rs`迁出管理状态结构、`status`、两项重新批准及`control`到私有`engine/management.rs`，主文件538→400行，新模块151行。`engine::Status`通过父模块重新导出，字段及StatusEntry仍私有；状态ID继续借用，不增加字符串副本。三块原内容逐字核对，主文件中的旧实现已删除；测试仅补其自身使用的PluginState显式导入，断言和业务旅程不改动。

管理操作仍在同一个Engine上执行。批准成功才取消旧投递；停止应用先禁用、再取消、最后清空状态/视图；启动失败仍沿原禁用及错误优先级；扩展启动保留缺失/重复、应用授权及视图、扩展启用的顺序。状态查询只读，不取得授权或操作在途owner。实际计算与初始化继续复用唯一apply，授权/状态/队列/取消/join均不转移到新的对象。

最终workspace库135项及二进制27项共162项功能通过，其中事件库79项和事件二进制17项已含正常→撤权/停用→旧结果拒绝→明确重新批准/启动→新操作及收尾的既有旅程；16项真实网络过滤。格式、workspace all-targets Clippy通过；锁定离线Release及文档检查、完整220文件基线与最终源码/迁移内容摘要/差异/命令日志统一见`.cache/engine-management/validation.json`。初次格式检查多余空行、初编译测试的隐式父模块导入失效均已纠正并保留日志，不属于行为缺陷红测。

对照基线与三个最终代码文件核对签名、可见性、所有权及执行顺序，并复核 Web、SDK、队列和连接的所有者，未发现阻断问题。属于同任务协作，不是独立安全审计。无新权限、线字段、状态、线程、锁、队列、依赖或版本，不新增镜像实现及迁移测试框架。此项是模块化整理，不宣称新业务能力、性能改善、完整审查无缺陷或M1出口通过；未运行Rust集成/doc、SDK/Web/Python功能、真实网络/浏览器、负载/低配或外部研究，历史期限/长尾及RF-01–03继续开放。

## 输入拒绝反馈与状态刷新

2026-11-04核对真实消息顺序时发现：actor在应用仍可用的输入拒绝后，先向同一连接发送匹配的rejected result，再发送当前snapshot；原页面只保护accepted提示，紧随的快照会把拒绝解释和请求号覆盖成ready。另一主体的后续快照也会清掉本地文本校验的拒绝提示，用户难以据此检查草稿并决定新操作。

修复只在原snapshot分支末尾同时保留accepted/rejected反馈；完整协议检查、渲染、修订/inputRevision/requestFloor更新及等待清理均继续执行，仍由既有status节点拥有当前提示。单纯编辑不清除反馈，新的明确提交、登录/退出、unavailable或连接失效沿原规则更新；已完成拒绝不重新算成结果未知。具体边界先写入[会话契约](../../contracts/host/event-sessions.md)，无新反馈缓存、结果历史、计时器、权限、协议字段、线程或依赖。

扩展原有两条Web旅程，没有增加独立短样例：一条在两种viewVersion下正常接受→非法Unicode/字节拒绝→合法快照→精确字节Unicode新输入恢复；另一条以viewVersion1、固定inputRevision2完成正常接受→另一主体改变完整修订→stale拒绝及紧随快照→持续状态更新/旧结果→显式修正恢复→worker失败拒绝及快照→新输入成功。所有缺陷观察先保存，完成新操作和模拟计时器清理后才集中断言，旧实现同样完成收尾。

最终同一测试源码在旧生产下退出1、两项失败：10个本地拒绝观察及3个stale/后续更新/一般拒绝观察均实际被改为ready；新生产定向两项通过，已含于完整SDK/Web54项，不重复计数。事件库77项非网络功能、类型/格式、事件服务all-targets Clippy及锁定离线workspace Release通过，16项真实网络过滤。精确命令、最终旧红源码、日志及摘要在`.cache/next-core-review/validation.json`。回归用例复现了旧实现的问题。另核对了 FIFO 顺序、执行器和运行时。这是同一任务协作，非独立安全审计。

本轮整理进度首页，将重复轮次叙述归并为当前能力、证据范围和开放缺口，历史结果仍在原台账。未运行真实TCP/TLS、浏览器、负载或全workspace功能，不规避此前拒绝的执行；没有取得新性能/低配或RF-01–RF-03出口资格，项目版本保持0.1.0。

## 输入重建的等待状态与工具停机终态

2026-11-04，本轮收口两个已确认的恢复缺口。页面未确认输入期间，合法快照移除再重建表单时，新发送按钮必须从原pending派生禁用状态，原匹配结果、5秒等待、节点身份及草稿规则按[会话契约](../../contracts/host/event-sessions.md)执行，不增加第二份等待状态或自动重放。

验证工具ServerProcess的shutdown仍要求原存活进程收到quit并在5秒内退出0，close唯一负责进程组、reader及管道回收；成功路径还须在reader已join且回收完成后检查其终态。只有正常EOF可以接受，队列丢失、超出原4KiB字节行预算、残行、坏编码或读取故障均保留原server_control静态错误，不能因直接进程退出0而报告server_shutdown_succeeded。进程非零/超时/提前退出错误及close清理故障优先级保持；不让只负责回收的close取得停机成功资格，不新增轮询、线程、输出协议或预算。

旧页面在两条新旅程中均实际失败，日志`.cache/recovery-state/web-red.log`退出1：正常请求已确认，第二条pending经合法快照移除/重建input后，新button的禁用断言为false。红测第一条只执行到accepted分支的该处断言，第二条同样尚未进入后续超时/恢复断言；不称旧实现后续全部行为已动态验证。生产在render末尾借同一send节点，将disabled直接从pending投影，无第二份状态。

旧工具实际红测`.cache/recovery-state/shutdown-red.log`退出1：先收集全部五例，合法完整行+EOF正常，坏UTF-8、4096无LF、短残行与129行超过128槽队列的四例各已记正确reader_error，原shutdown却均无错误返回。每例均已确认故障进程退出0、旧owner回收及新实例metrics/正常退出0后才统一断言，四个子断言失败。生产只在原finally close之后检查同一reader_lock内的终态；缺少正常EOF也以read_failed拒绝。原退出/清理路径逐字保持，不把这个验证工具缺陷称为服务器授权绕过。

修复后新增Web两项覆盖accepted/rejected解除等待、新节点草稿、错误ID不释放、新token/递增请求号、原计时器身份保持、提交后4999/5000ms超时及新连接拒绝旧帧/回调；与原SDK/Web全部54项一并通过。accepted迟到分支是renderer防御性逻辑验证，未证明当前actor/WSS实际产生该消息顺序。Python新增一项真实匿名管道旅程覆盖上述五例；整个回收模块9项通过，包含既有EOF、坏流、提前/非零/超时退出及新实例恢复。Web使用模拟DOM/socket/时钟，管道使用真实本地子进程，均不代替TLS、实际浏览器、焦点/IME或产品负载取证。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 新缺陷红测 | Web两项失败；Python一旅程四种故障子断言失败，旧源码与最终测试快照及日志见`.cache/recovery-state/` |
| SDK/Web | 类型检查与54项测试通过，含新增2项；定向Web2项已含总数，`sdk-typecheck.log`、`sdk-tests.log`、`web-targeted.log` |
| 工具回收 | `browser-cleanup-retry.log`共9项通过，含新增1项。首次`browser-cleanup.log`中既有EOF旅程清理遇killpg EPERM，随后ps被沙箱拒绝，9项中1 error；获准沙箱外重跑同组本地测试后通过，保留原失败，不称首次全绿 |
| workspace与静态 | Rust源码未改；当前默认并行204功能＋1doc通过，含startup7，14真实网络过滤/1性能忽略；fmt、all-targets Clippy -D warnings、锁定离线workspace Release及66Markdown通过 |

完整命令、原日志、205源基线/全部差异和产物摘要见`.cache/recovery-state/validation.json`。各记录检查有180秒外层监督与finally进程组清理，无超时/遗留后代报告，不等于逐PID/FD独立审计。一次从SDK目录调用根目录runner在导入processes前失败，未启动任何检查，随后从根以npm --prefix调用；该入口错误不计测试结果。

两处修复分别覆盖页面和工具管道。页面新增两条测试，另核对管道、错误优先级与资源所有权。没有新增依赖、线程、队列或业务插件，六包/策略、Rust和自有0.1.0保持。只读另见NetworkProxy的handler列表按实例累计64条限制；其预算性质及后续接入恢复仍待独立核对，本轮未改该TLS夹具或声称其并发资格。

本轮未执行真实TCP/TLS、浏览器、性能负载或外部研究，未定位历史5项startup期限失败、64KiB并发4 worker超时及事件129.5ms长尾；低配/高在线/长稳资格与M1四组出口保持开放。

## 受信管理状态查询

2026-11-04，增加受信stdin只读`status`。原批准返回control_ok只能确认一次决定，历史metrics不能表示当前阻断；现在输出应用与可选扩展的id、实际生命周期state和call_error，未安装扩展为null。例如应用正常、扩展补齐许可后尚未显式启动时：

```json
{"application":{"id":"dev.ekdys.chat","state":"enabled","call_error":null},"extension":{"id":"dev.ekdys.autoreply","state":"disabled","call_error":"plugin_disabled"}}
```

字段、原错误优先级及观察边界以[事件契约](../../contracts/host/events.md#受信管理状态查询)为准：自然到期保持enabled但permission_denied；停用后批准保持disabled，扩展先检查自身三项再采用同一次应用前提结果。缺失、拒绝和到期不再细分，不能由其中一项检查推断逐项grant。实际Package对应Host状态缺失则整条管理拒绝，不静默降成null。

整理核心检查职责：Host::check_call直接共用原authorized，只返回当前前提是否成立，不签发票据；Engine.view及扩展查询用它，删除原视图检查后立即丢弃的CallTicket与其ID复制。实际应用执行、扩展投递和最终交付仍用原begin_call/validate_call/finish_call。Host.status仍按原接口复制自身ID，查询结果ID借Package；本轮没有整体零分配或实测性能收益结论，也不为查询扩大授权模型。

actor沿原有界Command邮箱单独路由status，不改变广播与周期通知去重；Engine只借用自身及Host，不执行/重放、授予/启用、poll/cancel/join或改业务状态/修订/floor/历史metrics。输出不包含正文、视图、期限、代次、票据或会话凭据。空call_error仅为当前前提检查通过，不代表owner已回收、队列有空位、会话有效或后续执行一定成功；回复后原actor循环仍可处理后台结果。这是新增管理观察能力，没有将原来缺少查询称为安全缺陷。

Core扩展原两项生命周期/耗尽旅程，证明重复观察不推进代次或延长期限，重新批准不能复活旧票据，耗尽后仍按原错误优先级拒绝；原到期点为测试内受控设置，不声称真实等待。Engine新增两项顺序旅程：双主体正常业务后，将扩展read和应用handle各自缩为真实1ms许可并循环观察到期，覆盖续别项不能恢复、扩展自身错误优先、主应用前提、撤权后补齐仍Disabled及独立启动/新业务；另分别卸载真实Host应用/扩展项，确认Package仍在时整条plugin_missing。正常初始化使用900秒许可，不要求业务在1ms窗口内完成。

原在途批准旅程增加三阶段查询：在途且排队、已取消但尚未返回、线程完成但尚未poll。每次比较原线程身份/取消位、队列与原票据校验结果、Host状态/代次、业务state/view/修订/floor和完整metrics；查询均保留原owner，随后原poll继续join并拒绝stale_ticket。actor扩展原7项中的管理、到期、逐项恢复和无扩展流程，核对JSON形状、无额外执行/发布、完整metrics保持和跨周期不可用去重；指标比较安排在静止阶段，不承诺后台活跃时跨命令指标相同。无生产故障钩子或新计时/线程/队列。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| Core与Engine | Core原2项扩展通过；Engine共34项通过，含新增2项及原owner旅程扩展，`.cache/control-status/core-targeted.log`、`engine-targeted.log` |
| actor管理与通知 | 原7项扩展通过，`actor-tests.log`；客户端为合成有界队列、计算为受控evaluator，不是真实WSS |
| 最终workspace非网络功能 | 默认并行、原期限下204功能＋1doc通过，含startup7；14真实网络过滤、1独立性能忽略；上述定向均含总数，`workspace.log` |
| 静态、构建及文档 | fmt、all-targets Clippy（-D warnings）、锁定离线workspace Release及66份Markdown通过；命令/日志、205源基线/完整差异与产物摘要见`.cache/control-status/validation.json` |

扩展 Host 的两项既有测试，并复核 Engine、actor、生产代码及验证范围。check_call增量按该范围核对后本地受限契约保持Reviewed，事件/会话仍Draft。六参考包/策略、依赖、SDK/Web/Python及自有0.1.0保持，未执行真实TCP/TLS、浏览器、性能负载或外部研究。实际CLI/WSS查询/批准组合、低配/高在线/长期稳定资格未取得；历史5项startup期限失败、64KiB并发4 worker超时、事件129.5ms长尾和M1四组出口继续开放。

## 扩展权限的逐项重新批准

2026-11-04，补齐扩展撤权/到期后的管理恢复入口。受信stdin用`approve extension subscribe`、`approve extension read`、`approve extension invoke`分别申请订阅、正文读取和应用调用权限，每次只显示并确认选中一项的ID/能力/范围/用途及900秒期限。Host为该项建立新期限，其他许可保持；control_ok只确认本项决定，不表示全部权限齐备或扩展已恢复。拒绝新申请不撤销原有效许可，普通字符串不能直接授予。契约先行同步，仍为Draft，自有版本保持0.1.0。

将启动/应用审批中的单项输出与确认提取为私有request_permission，运行时扩展只借用选中Permission，不遍历批准三项。显示manifest仅从启动同意后实际安装的Option<Package>取得，None直接明确extension_unavailable，不提示、不消费下一命令或隐式安装。Engine始终从自身不可变Package取目标，调用原Host.decide；未声明能力由Host以capability_undeclared拒绝。成功后才清空旧排队/取消在途，原InFlight独占join，扩展整体新代次使旧三项票据失效。actor新增互斥的ApproveExtension(Capability)动作，不广播未变化的应用视图；没有新授权表、队列、线程或HTTP管理入口。

批准不执行enable或处理器，不改应用许可、state/view、两种修订、主体floor或会话。必需权限撤销/stop后的Disabled保持，逐项许可齐备仍须独立start extension并复核原主应用前提；批准自身不要求主应用可用。仅自然TTL失效而仍Enabled时，三项许可齐备后可接收新事件，重复start仍already_running；可选权限拒绝但未停用也沿同一Host语义。当前参考扩展三项均required，测试以另一已准入合成manifest覆盖可选能力。每次新批准都会使旧工作失效，不重新投递失效期间的事件。EOF、输入/输出和owner故障、3秒响应等待及network→actor→control终态优先级保持；超时/断开不证明决定未生效，不自动回滚或重试。

Engine新增三条顺序旅程，分别覆盖三cap在途/排队时非法能力与普通字符串拒绝保态→选中一项批准→原三张扩展票据失效但应用票据保持→原线程迟到结果拒绝/join→新投递；全部撤权→应用停用时单项批准仍可进行→应用恢复后部分批准仍拒绝启动→齐备仍Disabled→显式start及新事件；正常业务后缩短真实许可并观察逐项到期→批准一项不恢复其余过期项→仍Enabled的扩展在齐备后仅处理新投递。真实Host维护授权，不用生产假钟或毫秒窗口完成初始化。

actor扩展原故障/恢复和无扩展两主体旅程，验证普通字符串拒绝、单项批准/缺失扩展无应用执行或发布、部分批准不能启动、齐备仍不自动运行，新事件才产生扩展提交。app扩展原真实Unix输入/监督旅程，核对app/read/subscribe/invoke各需自己的yes、拒绝不产生typed动作、普通metrics继续；新增未安装扩展连续申请后metrics/quit仍可执行，验证不吞输入。四种审批入口共用EOF/满预算/残行/编码故障及新实例恢复，后台故障矩阵增加扩展命令/半行确认。测试后台体为stub、actor客户端为合成队列、计算为受控evaluator；提示后进入阻塞未单独同步，50ms无提前动作观察依赖调度，不称真实CLI/WSS、运行时断管或新900秒再次到期验收。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| Engine新增旅程 | 3项通过，`.cache/extension-approval/engine-targeted.log` |
| actor与管理监督 | actor共7项、app共9项通过；既有旅程扩展及新增1项未安装扩展旅程，`actor-tests.log`、`app-tests.log` |
| 最终workspace非网络功能 | 默认并行、原期限下202功能＋1doc通过，含startup7；14项真实网络过滤、1项独立性能忽略，定向已包含、不重复计数，`workspace.log` |
| 静态及构建 | fmt、all-targets Clippy（-D warnings）和锁定离线workspace Release通过，`format.log`、`clippy.log`、`release.log` |

命令/日志、205文件基线/完整差异与产物摘要见`.cache/extension-approval/validation.json`。实现及交叉复核覆盖 Engine 的三个操作流程和 actor 调用方。未新增依赖，参考包/策略、SDK/Web/Python保持；不执行真实TCP/TLS、浏览器、性能负载或外部研究，不新增低配/高在线/长期稳定资格。历史startup、64KiB并发4 worker期限及事件129.5ms长尾、M1四组出口继续开放。

## 应用权限的重新批准与保态恢复

2026-11-04，补齐应用授权到期后的管理恢复能力。此前Engine仍保存原state/view，但Host拒绝访问；`start app`不续权，已有视图时返回application_already_running。现在受信stdin接受`approve app`，重新显示同一已准入应用的ID、唯一AppHandle权限、scope:self、用途及900秒期限，取得新的明确yes后才发送类型化批准动作。拒绝新申请不调用Host.decide，不撤销或延长现有许可。原始命令字符串继续unknown_control，页面、HTTP与插件均无批准入口；无自动续权、批量扩展批准或新授权框架。规则先写入两个Draft契约，自有版本保持0.1.0。

app在转交不可变Package给Engine前保留一份仅供提示的manifest快照，不复制源码、不重新读取包或建立授权表。启动使用request_startup_consent，运行时用request_permission只申请AppHandle；提示写入/刷新成功后才读取，运行时同时监督原两个owner退出端点。只有完整解析后的yes构造ControlAction::ApproveApplication(AppHandle)；deny、YES、空行等明确拒绝，EOF不批准并正常收尾，超限/编码/I/O和后台失败保持原终态优先级。普通字符串Command及已确认ApproveApplication互斥，替换旧Control.command，没有兼容入口。原有界邮箱和3秒响应等待保持，超时/断开或stdout失败不能证明授权未生效，也不回滚或重试。

Engine只在Host成功写入900秒新许可并推进代次后取消旧扩展工作：清空排队、发布原取消信号，InFlight继续独占迟到结果的join与最终票据复核。不启用应用/扩展，不调用处理器，不重置业务状态/视图、两种修订或主体请求号。仍启用且保留视图的到期应用可恢复原状态；已停止的应用继续停止，独立start才从空状态初始化。扩展自己的授权保持，重新批准应用不能恢复被撤销的扩展权限。成功后actor沿同一次Engine.view广播并同步既有不可用去重观测，不新建状态源；管理成功不保证客户端已经收到。

两条新增Engine旅程使用真实Host及受控evaluator：双主体正常操作后缩短真实许可并观察到期→拒绝消费已观察请求号→重新批准保态/修订/floor→旧号拒绝/新号成功→stop后批准仍disabled→独立start；在途与排队→批准清队/取消且原线程owner保留→故意忽略取消的合法迟到结果按stale_ticket拒绝并join→新投递恢复→扩展撤权后批准应用仍不重授扩展。到期不是假时钟，正常业务完成后才缩短许可，不要求在毫秒窗口内完成业务。

actor扩展原两主体自然到期旅程，验证未确认字符串拒绝、typed批准恢复相同状态/修订/floor、新请求继续和stop后批准不自动start；保留独立停止跨周期通知去重旅程。app新增Unix输入旅程覆盖正常metrics→连续拒绝→无新yes不发批准动作→yes只发一次→普通命令及quit；EOF、满256字节无换行、残行EOF与坏UTF-8均不发批准并join，新实例恢复。原四类后台失败矩阵增加批准命令和残缺确认尾随输入。该矩阵没有“已显示提示后等待”的同步点，退出可在命令读取前抢先，不声称已确定复现提示后的阻塞唤醒；两退出端点接线另经静态交叉复核。app后台体为stub，actor客户端为合成队列，均不冒称真实CLI/WSS端到端或运行时断管取证。未等待新900秒许可再次到期。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| Engine新增恢复旅程 | 2项通过，`.cache/app-reapproval/engine-targeted.log` |
| actor与管理监督 | actor共7项、app共8项通过，含扩展旅程及新增2项审批/收尾旅程，`actor-tests.log`、`app-tests.log` |
| 最终workspace非网络功能 | 默认并行、原期限下198功能＋1doc通过，含startup7；14项真实网络过滤、1项独立性能忽略，定向均已包含、不重复计数，`workspace.log` |
| 静态及构建 | fmt、all-targets Clippy（-D warnings）、锁定离线workspace Release通过，`format.log`、`clippy.log`、`release.log` |

验证命令、原日志、205文件基线/精确差异与产物摘要统一见`.cache/app-reapproval/validation.json`。复核覆盖 Engine 的两条操作流程、actor 和应用监督测试，并核对性能证据适用范围。未新增依赖、线程、队列或HTTP路由；六包与允许名单、SDK/Web/Python不变。真实TCP/TLS、浏览器和性能负载未运行，没有新增低配、高在线或长期稳定资格；历史三类失败及M1四组出口保持开放。

## 受信管理的引导凭据撤销

2026-11-04，针对 RF-01 增加 `revoke credential 1` 与 `revoke credential 2`：受信 stdin 可停止对应引导秘密在当前服务进程再次登录，同时撤销当前会话并发布原连接关闭信号。它与只撤销当前会话的 `revoke session` 分开，精确语义见 [会话契约](../../contracts/host/event-sessions.md)。这是新增能力，未将原来的会话撤销语义误报为漏洞，也没有旧实现行为红测。

唯一会话表拥有可撤销的引导校验值，启动Config经`CredentialHashes`严格解析后在bind时转移，不保留第二份失效列表。2026-11-05起引导凭据的长期状态只保存32字节摘要，原始引导令牌不再存入服务端配置或会话表；另行颁发的会话token仍由原会话表持有，格式与边界见[启动记录](startup-files.md#引导凭据的单向校验值)。下表仍为2026-11-04撤销切片的原始验证身份。窄 SessionControl 在原锁内移除目标校验值并复用原会话撤销步骤，active 登记继续归原 Lease。app 以私有 SessionCommand 区分两类管理操作，在 actor 邮箱前精确分发；不改变 Host 权限、应用提交、主体请求号和原监督收尾职责，不增加依赖、队列、线程或 HTTP/插件接口。

新增纯状态旅程轮流以两个主体为目标：合法登录及活动登记→普通会话撤销后显式重登→凭据撤销与重复撤销→旧 token/旧秘密拒绝→另一主体保态→非法目标/毒锁明确拒绝→以新凭据新建会话表后成功登录。扩展既有管理满邮箱旅程核对四条命令、错误响应、畸形命令不调用管理及后续 metrics；原 Unix 控制输入/监督故障矩阵在两类命令后检查四种后台终态、半行/确认等待及两个 owner join。活动登记为合成状态，管理回调和后台工作受控，不代表实际 CLI/WSS、Close、401 响应或 Lease 释放已验证。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 纯会话/解析/速率规则 | 8项通过，`.cache/credential-revoke/session-rules.log`；包含新增双主体旅程 |
| 最终事件库非网络回归 | 77项通过，0失败，16项真实网络过滤，`event-nonnetwork.log`；包含上述规则，不重复计数 |
| 可执行入口回归 | 独立二进制目标17项通过，含管理路由/监督、控制输入和诊断，`app.log`；与库测试合计94项功能 |
| 静态与构建 | fmt、事件服务all-targets Clippy（-D warnings）、锁定离线workspace Release、67篇文档检查通过；源码差异/产物摘要统一见`.cache/credential-revoke/validation.json` |

同步 [RF-01本机参考运行与信任边界](reference-boundary.md)，明确当前环境、部署、操作者/宿主/worker/Web职责、秘密与明文实际落点及RF-02所需输入。凭据撤销仅限当前进程；使用旧校验值配置重启会重新允许旧令牌，恢复前须由操作者更换令牌及对应配置。历史String释放与当前校验值移除均不证明全部输入副本安全擦除，没有持久撤销、正式供钥/身份或产品秘密保管资格。核对会话接线、路由、监督流程及参考环境的验收边界。2026-11-04撤销切片未执行真实网络、浏览器或性能负载，不覆盖当时拒绝的完整检查/基准；RF-01尚有最低环境/正式信任决定，RF-02/03及历史故障继续开放。

## 受信管理的会话撤销

2026-11-04，补齐管理员主动撤销当前会话的能力。服务进入ready后的受信stdin接受`revoke session 1`或`revoke session 2`，成功返回`control_ok`；无当前会话时幂等，失败返回`control_rejected <静态错误码>`。无需等待900秒绝对期限或浏览器主动logout。命令只由app管理入口直接路由，不经actor邮箱，不增加HTTP/插件管理接口；其余命令仍走原actor/Engine，未知拼写保持`unknown_control`。这是新增管理能力，没有把原先缺少该命令称为注销漏洞或缺陷红测。语义以[会话](../../contracts/host/event-sessions.md)及[事件](../../contracts/host/events.md)Draft契约为准。

Net给受信管理入口窄SessionControl，handle只持原会话表的Arc，不延长TLS、bus、metrics或listener的所有权。Shared与handle共用同一Arc<Mutex<Sessions>>，无副本、撤销列表、新队列或后台线程。revoke先验证subject为1/2，再于锁内发布目标active.close并清空session；原active登记及connection编号保留，由原Lease负责释放。logout复用同一私有撤销操作，删除重复close/清session块，原Cookie/期限/错误顺序保持。非法主体返回invalid_subject，失效锁返回session_lock_failed且不恢复认证；撤销与登录/注销按原锁内顺序生效。

另一主体、Host授权、Engine业务状态/修订、主体requestFloor及已接受扩展事件均保持。引导凭据仍有效，显式新登录可恢复会话；旧Cookie在服务器失效但不会被stdin清除。control_ok确认失效和关闭信号已发布，不证明网络owner已退出/join、浏览器已收到Close或已交付内容被收回。客户端输入在开始及最终提交复核原close，撤销后复核到关闭则session_closed保态；这不是管理撤销与提交的原子事务，已提交结果不回滚。输入预算、其余actor管理命令的原3秒响应等待、输出失败停机及network→actor→control收尾优先级保持。

新增两条内存组合旅程：双主体合法登录/合成活动登记→非法主体拒绝保态→撤销及重复撤销→另一主体保态→原active登记保留→新登录恢复→真实Mutex poison后明确拒绝且状态保持→独立新会话表恢复；真实Engine及受控evaluator正常处理→计算候选后调用生产SessionControl撤销→最终session_closed且视图/修订不变→旧关闭调用拒绝→另一主体继续→重新登录不重置请求号→旧号拒绝/新号成功。候选count序列为0/1/2/2/3，验证失败候选未进入真实Engine state；主体1在途请求2已观察并消耗，关闭后新请求3未消耗，新登录旧请求2仍拒绝。

管理路由新增旅程在actor邮箱已满时直接撤销，覆盖显式锁错误响应、非法命令不调用撤销及后续metrics恢复；另在原真实Unix控制输入/BackgroundThreads故障收尾旅程插入撤销命令，保留四类后台故障、空/半行输入、两个owner释放及join。这里的撤销回调与后台工作受控；内存活动登记释放仅模型化原I/O owner，不冒称实际socket、WSS Close、Lease回收或真实CLI已就绪后的端到端撤销。原真实网络夹具只迁移Shared.sessions的Arc构造，实际14项网络测试未执行。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 定向会话/Engine组合 | 新增2项通过，`.cache/session-revoke/session.log` |
| 管理路由与监督 | app共6项通过，含新增1项路由旅程及扩展既有后台故障旅程，`app.log` |
| 最终workspace非网络功能 | 默认并行、原期限下194项功能＋1doc通过，含startup7；14项真实网络过滤、1项独立性能忽略，定向结果均已包含、不重复计数，`workspace.log` |
| 静态、构建及文档 | fmt、all-targets Clippy（-D warnings）及锁定离线workspace Release通过；文档检查、205文件基线/完整差异、命令/日志、六包和产物摘要见`.cache/session-revoke/validation.json` |

验证覆盖会话管理和 Engine 的组合调用。复核范围包括调用方与测试。检查均有180秒外层监督与finally进程组清理，无遗留后代报告，不等于逐PID/FD独立审计。依赖、六参考包/允许名单、SDK/Web/Python及自有0.1.0保持；没有真实TCP/TLS、浏览器、性能负载或外部研究，没有新增低配资格。历史startup、64KiB/并发4 worker期限、事件129.5ms长尾以及M1四组出口继续开放。

## 处理器输入的借用序列化

2026-11-04，将应用输入的私有ApplicationInput统一命名为HandlerInput，供同样调用handle的应用与扩展共用。扩展原先通过json!先创建临时Value对象，其中delivery.event及payload被复制，再序列化为执行线程所需String；现在同步借用原事件和null状态直接序列化，删除临时树。线程仍拥有String，原Delivery及因果/授权票据转交InFlight；开始前授权、已准入源码引用、取消、线程创建/失败计数、队列及join顺序保持。扩展JSON顶层键顺序从event/eventVersion/state改为eventVersion/state/event，字段和值相同；当前第一方插件与worker/runtime按字段解析，包准入只校验manifest/source，没有输入原始字节身份。不声称文本逐字相同、任意JS无法观察键序或全程零复制。

此次属于私有输入职责与复制整理，没有新的行为缺陷红测，也没有新增镜像单测。复用既有正常投递、有限队列、重复启动、在途撤权/停启、旧代次/输入前提拒绝、失败保态、显式收尾及新操作恢复旅程；默认并行workspace190项功能＋1doc通过，含startup7，14项真实网络过滤、1项独立性能忽略。fmt、all-targets Clippy（-D warnings）、锁定离线workspace Release及文档检查结果、205文件基线/精确差异、命令/日志/产物与六包摘要统一见`.cache/next-core/validation.json`；各检查180秒监督及finally进程组清理，无遗留后代报告。SDK/Web/Python、全部测试、依赖、六参考包/策略及自有0.1.0保持，不重复执行未改套件。

核对输入借用、线程所有权、授权、记录保护与包准入，并与基线核对。三个核心模块及扩展取消/停启审查未确认新缺陷，不据此作全面无缺陷保证。本轮未执行真实TCP/TLS、浏览器、性能负载或外部研究，没有测得延迟/内存或低配收益；历史startup、64KiB/并发4 worker期限与事件129.5ms长尾、当前网络回归及M1后三组出口继续开放。

## 控制帧应答的写入预算

2026-11-04，静态核对生产调用与锁定的tungstenite 0.30.0源码：宿主在ws.read前设置250ms写截止，但一次read可以持续处理合法未结束分片，超过该窗口后才收到Ping。tungstenite此时排队Pong并返回完整Ping，不先刷出新应答；宿主原控制分支随后沿用过期窗口flush，可能将可响应连接关闭为websocket_write_failed。当前仅在原速率检查通过后、显式flush前重新设置WRITE_TIME，沿用Close已有的独立应答窗口；没有延长会话绝对期限、撤销/停机或读取边界，也没有修改rustls读内部的TLS写入。生产差异只有该注释与赋值，无新状态、依赖、线程或兼容分支。

新增真实网络旅程复用原Fixture：登录及正常往返→合法空续帧维持分片读取→超过旧写窗口后Ping→完成分片及新往返→Close/Disconnected、旧出站通道失效与队列释放→新登录往返/关闭→listener显式join并核对指标。测试以唯一出站marker的队列深度/出队计数和Pong先于marker的实际顺序共同确认同一次read跨过旧写窗口，不能只凭sleep判定；调度间隙使marker先到时最多重试三次，最终未满足前提必须明确失败，不跳过或记通过。该旅程目前只完成编译、枚举和静态复核，尚未运行；没有真实网络红测或行为绿测，不将测试中的恢复断言写成已验收。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 编译及测试枚举 | 事件lib编译通过，71项可发现，含新增控制应答旅程；net::tests现14项，仅枚举不执行，`.cache/control-write/test-list.log` |
| workspace非网络回归 | 默认并行、原期限下190项功能＋1doc通过，含startup7；14项真实网络过滤、1项独立性能忽略，`.cache/control-write/workspace.log` |
| 静态与构建 | 最终fmt、all-targets Clippy（-D warnings）、锁定离线workspace Release通过；首次fmt只因新增测试换行失败，修正后通过，`format.log`、`format-final.log`、`clippy.log`、`release.log` |
| 文档与身份 | 文档检查、205文件基线/当前源码、精确差异、命令/日志、六份实际参考包及Release摘要统一见`.cache/control-write/validation.json` |

各检查有180秒外层监督及finally进程组清理，无遗留后代报告；这不是独立OS进程树审计。原13条网络旅程与夹具逐字保持，SDK/Web/Python、依赖、六参考包/策略及自有0.1.0保持，未重复运行未改套件。复核涵盖生产调用、锁定版本依赖的行为和测试边界。本轮未执行真实TCP/TLS、浏览器、性能负载或外部研究，不宣称网络恢复或低配性能资格；历史startup、64KiB/并发4 worker期限和事件129.5ms长尾失败及M1出口继续开放。

## 扩展结果的所有权转移

2026-11-04，complete_extension已拥有完整解析结果，却为转换Invocation再次深复制非null调用子树。现保留自有可变Value，fields只校验不遮蔽，再由take将子树转入原反序列化校验；三处逻辑替换，其他处理顺序保持。精确顶层字段和版本检查仍先于显式null，故缺字段不能借索引的默认null变成合法无回复；取走子树后不再使用该临时解析结果。应用/扩展票据、原始预算、严格JSON、调用字段/文本、当前输入前提及apply最终复核/提交与计数保持，无新schema、Option或兼容解析。

复用既有故障/合法null/恢复、输入前提、公开动作和在途撤权/重启旅程，不为内部复制整理新增镜像测试或缺陷红测。最终默认并行workspace190功能＋1doc通过，含startup7项，13真实网络过滤、1性能忽略；格式、all-targets Clippy（-D warnings）、锁定离线Release及文档检查见`.cache/extension-output/validation.json`。初次格式检查仅因fields调用换行失败，已按rustfmt修正并通过，保留原日志；各检查180秒监督并finally回收，无遗留后代报告。完整204文件基线、精确差异、命令/日志及产物摘要同见清单，测试/SDK/Web/依赖/六参考包与策略及0.1.0保持。

迁移后的测试与实现边界已核对。仅删除这一次宿主子树复制，不据此宣称零复制、延迟/内存或低配收益。未执行真实网络、浏览器、性能负载或外部研究；历史期限/事件长尾、正式身份/存储恢复/隔离及M1出口保持开放。

## 扩展源码的只读共享

2026-11-04，删除start_next每次投递对不可变已准入JS的to_owned复制。生产只有四处替换：Engine私有扩展字段持有Arc<Package>，原形状校验/安装/批准/启用后一次接管，每次执行克隆包引用，线程内借source。公开构造参数仍是Option<Package>；Package不增加Clone或可变接口。任务引用在返回、执行失败、panic或spawn失败时释放；InFlight继续独占取消与join，引用存在不改变Host权限或代次，旧结果仍须原票据复核。

这是删除重复分配，不是新发现的行为漏洞，没有编造红测或增加Arc计数镜像测试。复用已有包准入、正常投递、有限队列、在途停用/撤权/重启、旧代次拒绝、故障后恢复和Drop取消回收旅程。默认并行workspace190功能＋1doc通过，startup7项已含，13真实网络过滤、1独立性能忽略；格式、all-targets Clippy（-D warnings）、锁定离线Release及66份Markdown检查通过。源码/测试/六份实际包的边界证明、204文件基线、检查命令/日志及产物摘要见`.cache/extension-source/validation.json`；各检查有180秒监督及finally进程组回收，无遗留后代报告。

核对四处替换、相关类型与生命周期，以及快照和摘要。没有新依赖、协议、SDK/Web或测试变更，项目/SDK仍0.1.0；本轮未执行真实网络、浏览器、性能负载或外部研究。只确认删除宿主投递时的源码复制，不宣称全程零复制、延迟/峰值内存改善或低配资格。历史期限/长尾和M1出口保持开放。

## 事件号与提交修订的统一归属

2026-11-04，整理Engine的状态权威：原revision从0、next_event从1开始，每次成功apply同时加一，失败均不推进，所有生产路径始终相差1。现直接删除next_event及两个调用方的id生成，由私有apply在原候选修订检查后为非null事件赋相同id。初次/重启null提交仍消耗修订，应用停启不清零；扩展causation继续引用原Delivery触发id。授权、输出、连接复核及提交后入队顺序保持，没有新增接口、资源或兼容计数。最后MAX修订现在可提交，后续调用在执行前明确revision_exhausted；这是极限行为修正，不称实际安全漏洞或已测性能优化。

复用DeferredExtension和现有evaluator新增两条顺序旅程：正常输入/扩展→应用输出失败保态且请求号已消费→新操作重用未提交候选号→应用停启→新输入/扩展与显式收尾；正常往返→私有计数播种到MAX附近→输入MAX−1/扩展MAX→后续拒绝保态且不执行→收尾→新Engine合法恢复。原三处独立事件计数断言直接删除，已有修订和状态断言保留。旧版极限种子同时设置revision=MAX−2、next_event=MAX−1，维持真实不变量；红测2项中常规通过，末次扩展实际event_id_exhausted而非Ok(MAX)，退出101，相关收尾与新Engine操作已在断言前完成。最终只移除被删除字段的种子及整理两处断言换行，两条测试全绿。

最终默认并行workspace190项非网络功能＋1doc通过，startup7项包含其中；12项真实网络过滤、1项独立性能忽略。格式、all-targets Clippy（-D warnings）、锁定离线Release及66份Markdown检查通过；定向结果不重复计数。每条验证各有180秒外层监督、独立进程组及finally回收，未报告遗留后代。精确204文件基线、源差异、红版、命令/日志、六份实际参考包指纹与Release摘要见`.cache/event-identity/validation.json`。SDK/Web及其测试、依赖/策略/参考包保持，未重复执行前轮SDK/Web52项。

内部复核覆盖生产实现、契约和集成测试。测试未独立复跑，也未做独立安全审计。本轮未执行真实TCP/TLS、浏览器、性能负载或外部研究；不提供低配资格、持久ACK或跨进程去重。历史worker期限/事件长尾及正式身份、存储/恢复、OS隔离和M1出口继续开放，自有版本仍0.1.0。

## 页面请求号归属与登录界面

2026-11-04，发现页面lastRequestId跨连接保留：一主体合法请求号达到JS安全整数上限后，退出再登录另一主体，即使其首快照floor为0，页面仍拒绝发送。此上限可以由一次合法高编号输入达到，不需要实际发送同等次数。connect现在先退役旧socket和等待，再清空本地分配器，首个完整合法快照提供当前主体floor；同连接Math.max仍保持本地号不回退，Engine仍独占主体已观察号上界。同主体耗尽不因重登恢复，未知操作不自动重放，也不新增身份缓存或第二份服务端计数。

新增两条Web旅程：最后合法编号提交→确认或ACK未知→显式退出→另一主体floor0→新操作id1，期间旧消息、close/error及旧计时器不能干扰新ready/pending；同连接较低floor不能重用本地号，同主体floor耗尽后重登仍明确拒绝。三处既有夹具同时修正：两个已确认请求的恢复快照补入真实已观察号；交付前同步send抛错且floor0时，新用户操作可以分配id1，明确不自动发送旧正文。全局revision仍按同Engine顺序递增，只让floor按主体独立。

最终测试与原页面源码在隔离缓存树上实际红退出1：confirmed分支的新主体操作未发送，预期id1封套而实际undefined；同主体耗尽旅程已通过，pending分支红未到达。修复后两分支及全部52项SDK/Web测试通过，含36项Web；定向不另累加。原测试快照逆向重建后SHA严格匹配203文件基线，红树只替换原页面、保留最终测试与原夹具，未回写工作树旧生产。

整理已有index.html与独立app.css：系统字体、浅色双卡片、连接状态、键盘焦点、长文本换行及小屏单列；HTML与CSS共7,074字节，无框架、外部资源或动画。固定同源GET /app.css以text/css响应，沿用原CSP/no-store/nosniff；原hidden与认证元素保留，动态应用输入补可见关联标签。此页用于第一方登录和应用交互，管理授权仍在受信终端，不新增后台管理或M2–M4 UI选型；文案明确退出不撤销服务端已提交状态。

最终生产快照默认并行workspace188项非网络功能＋1doc通过，startup7项已含；12项真实网络过滤、1项独立性能忽略。格式、all-targets Clippy（-D warnings）、锁定离线Release及HTML/同源资源/hidden/CSP静态检查通过；文档与源码/产物摘要、命令和红绿日志见`.cache/request-sequence/validation.json`。每个检查各有180秒外层监督和finally进程组清理。验证覆盖页面与路由。复核包括队列、actor、执行器及页面边界。未运行真实浏览器布局/焦点/IME、TCP/TLS、性能或外部研究；不取得低配或视觉验收资格，历史期限/长尾与M1退出项继续开放，自有版本仍0.1.0，依赖、六参考包和策略保持。

## 监听线程异常展开的连接回收

2026-11-04，确认原Net::run仅在正常函数尾部join局部Vec中的连接线程；listener自身panic时，Vec直接丢弃句柄，外层监督虽能join监听线程与actor，却无法再等待这些连接。已有条件性panic入口是metrics的失效Mutex检查；当前数值更新本身没有已确认的常规请求致panic路径。本轮以受控展开验证所有权，未制造真实网络metrics故障，不称外部可触发漏洞。

将原完成线程轮询与尾部join集中到唯一私有`net/threads.rs::ConnectionThreads`，删除Net内联回收循环；owner只借原AtomicBool，持原Vec，无新取消状态或Arc复制。显式finish先确保停机已发布，再完整drain/join并聚合失败；Drop复用同一实现兜底，空Vec重复收尾无资源副作用。Net仍保存已发生的reap失败，保证后续正常join不掩盖它。app网络闭包删除重复的shutdown克隆及net.run之后的store，退出端点保持外层所有权。原连接上限8、限速、I/O期限与错误优先级保持，无线程池、框架、依赖或公开测试接口。

监听展开时先停止后续accept执行，owner发布停机并join登记线程，随后Net析构listener，最后外层退出通知关闭；没有宣称异常监听端口在join前释放。正常路径关闭listener后显式finish，保留`network_owner_failed`；原listener panic仍由主监督器报告`network_failed`，不被析构吞掉。回收不取得metrics/session锁、不打印，正常错误可返回；协作取消依赖原I/O期限及调度，不新增强制线程终止或join硬期限。

私有`net/threads/tests.rs`两条旅程调用实际生产owner，使用普通Rust线程与独占Arc资源，不创建socket。每次登记三个worker并先正常reap一个，再进入listener展开（连接正常或再次panic）、reap检出连接panic、finish首个连接panic四类过程；门控保留其余在途资源，核对先发布停机、listener仍等待、首个释放后仍等待第二个、全部释放后才结束，再以新owner正常恢复。测试观察窗口为有限夹具预算，不是生产硬期限。失败观察先保存，无条件发布救援/放开门控，收集资源释放并join外层listener后再断言；红版已丢失的连接句柄不能被测试补回，不将救援通知冒充join。

机械提取原Vec逻辑但尚无Drop的实际红测退出101：首个正常reap成功，listener原panic保留，但listener结束时shutdown=false、resources_released=false，两次等待观察均已提前完成；救援后独占资源释放，才报告首个停机观察断言失败。只到达第一种listener展开，后续参数未执行，不称旧实现所有路径均已复现。修复后两项定向旅程通过，已包含于默认并行workspace188项非网络功能＋1doc；startup7项已含，12项真实网络过滤、1项独立性能忽略。fmt、all-targets Clippy（`-D warnings`）及锁定离线workspace Release重建通过；文档检查、200文件基线/当前源码、红源码/测试、原始日志及产物摘要统一见`.cache/connection-threads/validation.json`。原12项网络旅程与夹具逐字未改，SDK/Web/Python未改未重跑；本轮未执行真实网络、浏览器、性能或外部研究。

对照契约核对回归结果、状态与资源所有权、异常展开及退出通知顺序。测试只验证私有线程owner及合成资源；真实TCP/TLS、Lease/监听端口释放、负载与低配资格仍待验证。历史startup、64KiB/并发4 worker期限与事件长尾失败继续开放；自有版本仍0.1.0，依赖/SDK/Web/Python/六参考包及策略未改。

## 注销请求的空正文与副作用边界

2026-11-04，确认旧`POST /logout`分支只检查声明正文长度，已经随请求头读入的额外字节不阻止会话吊销。无Content-Length或显式0却带尾随正文/第二请求字节时，原逻辑仍注销；该问题限于非法请求产生了原本应拒绝的副作用，不是跨主体授权绕过，也不称HTTP请求走私，连接仍只处理一条请求并关闭。

从连接路由中提取唯一私有`logout_session(&Head, &Mutex<Sessions>)`，删除原内联分支；它先拒绝非零声明长度或`raw.len()!=end`，再沿原顺序解析Cookie、取得会话锁、采样当前单调时间及调用Sessions::logout。先取锁再取时，避免锁竞争跨过绝对到期却使用较早时点。helper只返回实际注销/未认证/静态失败，外层独占400、401、503或200及清Cookie响应，全部响应I/O均在锁释放后。无网络框架、依赖、额外锁/线程、请求复制、生产故障注入或公开测试入口。

新增私有`net/connection/tests.rs`两条跨步骤旅程直接调用实际helper与真实内存Sessions，不复制注销逻辑、不创建socket：两主体登录及合成active登记→无CL或CL0尾随、第二请求、非零正文逐项拒绝并保留两会话/期限/登记/Arc身份/关闭标志→合法无CL注销→旧Cookie拒绝→同store重新登录及显式CL0注销恢复。另一条覆盖缺失、畸形、重复及确定未知Cookie，确定性过期、真实线程使Mutex失效并join、非法正文先于失效锁、合法形状Cookie才报告session_lock_failed，以及新store恢复；未用sleep或生产clock参数。合成active标志只证明注销信号与状态，不证明真实连接或Lease回收。

提取helper但保留原校验的红测实际退出101：首个无CL尾随请求返回`Ok(true)`而预期`invalid_http`，已触发真实Sessions注销；之后分支未到达，不声称旧实现全部失败序列均已执行。修复后定向两项通过且已包含于最终默认并行workspace186项非网络功能＋1doc；12项真实网络过滤、1项独立性能忽略。格式、all-targets Clippy（`-D warnings`）、锁定离线workspace Release重建及66份文档检查结果，199文件基线/当前源码、红源码/测试、日志、六包与产物摘要统一见`.cache/logout-validation/validation.json`。原12项网络旅程与夹具保持逐字不变，未重跑真实TLS/浏览器或性能。

补齐[插件网络目标允许名单](../../security/sandbox.md#网络目标允许名单与代理边界)，区分出站、入站监听、受信Rust代理和系统限制，并核实OWASP官方原文关于允许名单、解析与实际连接绑定、重定向和网络层防线的要求。这里只维护设计与后续验收，没有新增插件网络能力，也不采用新依赖；当前OS沙箱仍缺失。Chromium官方上游正文获取超时、官网只返回迁移入口，未将其当作已核实的设计依据；缓存保留获取结果。第三方依赖研究、应用网络/浏览器测试及性能负载未执行。

针对缺口补充两条测试，并复核生产代码、运行时及其所有权。网络设计草稿的来源已与官方资料核对。均为同一任务协作，非独立安全审计。自有项目/SDK仍0.1.0，依赖/SDK/Web/六参考包及准入策略保持；历史worker期限及事件长尾失败继续开放。检查只拒绝已缓冲尾随字节，不等待EOF、不保证发现随后到达的数据，不外推完整HTTP或平台资格。

## 输入拒绝与验证工具的失败终态

2026-11-03，将事件服务归入apps/ekdys-server（ekdys-server），内存数据保护归入crates/ekdys-protection；契约以plugin-host、worker、components、events、event-sessions、data-protection、package-admission及in-memory-messages说明实际责任。Rust错误类型为ServerError，工具进程owner为ServerProcess，端口配置为EKDYS_SERVER_PORT，工具错误使用server_前缀。调用方、测试、必需文件检查、SDK、参考插件与文档同批迁移，旧目录、入口、环境变量别名和双轨实现均不保留。M1继续以关键契约及实现证据收口，不因更名提前声明身份、持久化、供钥恢复、OS隔离或平台支持。

本轮修复三处已确认的失败边界：

| 触发与旧行为 | 当前行为与实际故障旅程 |
| --- | --- |
| 正常输入确认后，页面提交孤立高代理项仍实际发送，未在本地拒绝 | 提交复用原text校验，先于请求号/pending/计时器分配拒绝非法Unicode、控制字符及超限；保留草稿和当前输入权威，不清洗替换。两种视图均覆盖正常确认→高/低代理项、C1、超限拒绝→精确8字节emoji提交确认，后续合法请求仍只递增一次 |
| check_m1忽略argv，旧脚本--help实际运行首个检查 | main先解析帮助/拒绝未知参数，再进入原13条命令计划。真实CLI仅配临时PATH假cargo验证正常首命令→help0/坏参数2且marker不增→新默认调用；mock另核对完整计划、第三条失败止步及新调用恢复，不运行真实全检 |
| 工具close在服务退出7、提前退出7、退出超时后均无错误返回 | shutdown明确要求存活服务，发送并刷新quit后在原5秒内退出0；所有终态finally close，close仅回收进程组、join reader及关闭管道。正常metrics/退出→四种故障→新实例恢复均实际执行，正常恢复必须退出0；main在构造报告前要求shutdown成功 |

Web旧页面红测实际只到首个高代理项发送（socket.sent由1变2），后续分支未执行；红测试源码快照与新增旅程相同。CLI旧红实际在help返回1处失败，其他调用已收尾但后续断言未到达。旧服务收尾probe先完成三种故障及正常新实例的资源回收、metrics断言，再因三种close均无错误而失败；新验收显式调用shutdown，不把新增接口不存在当作旧缺陷红测。原始日志分别见`.cache/input-stop/web-red.log`、`check-cli-red.log`、`lab-red.log`，保留当时名称与字节。

新服务旅程还覆盖关闭stdin但owner存活：控制写/flush失败后，关闭缓冲stdin会再次失败，最终明确server_pipe_cleanup_failed，清理错误优先；不声称该分支实测到较早的server_shutdown_control_failed。无论成功或失败均核对直接进程已wait、reader停止、两管道关闭和owner引用释放，再验证新实例metrics及退出0。主流程现在先要求服务正常退出，再由ExitStack回收浏览器；报告增加server_shutdown_succeeded，只在全部收尾成功后输出。合成进程证据与main静态顺序检查不代替真实浏览器及网络停机验收，也不证明服务自行回收任意后代。

命名迁移的69份Rust/Cargo文件经记录的逆向替换全部匹配改名前基线，证明该部分仅命名/描述变化；Cargo.lock的67个第三方包完整字段不变。两个参考包仅调整展示/用途文案，实际TS重建JS后经过审查才更新对应摘要，其余四包不变；权限、scope及版本不变，不在构建或启动中自动登记允许名单。根README浓缩为项目与结果入口，具体行为留在契约和记录。

| 最终检查（均按新名称） | 实际结果与日志 |
| --- | --- |
| workspace非网络功能 | 171项功能＋1项文档测试通过；12项net过滤、1项独立性能忽略，原期限/默认并发；`.cache/input-stop/rust.log` |
| SDK／Web与类型 | 50项通过（含Web34项）；类型通过，定向Web1项不另计；`sdk.log`、`types.log` |
| 工具所有权／参数 | Python18项通过（ServerProcess8＋CLI2＋进程组8），ResourceWarning作为错误；`cleanup.log`，定向1项及CLI2项已包含 |
| 协议／报告有限规则 | 18项通过（发生器/报告13＋内存帧流5），与工具18项共36项Python回归；`protocol.log`，不执行真实网络类 |
| 静态／构建／文档 | 格式、all-targets Clippy、5个改动Python语法、锁定离线workspace Release与66份Markdown检查通过；`format.log`、`clippy.log`、`syntax.log`、`release.log`、`docs.log` |

工具18项首次在沙箱内因Darwin进程组EPERM后的ps查询被拒失败，日志另存cleanup-sandbox-failure；同一组有限非网络命令按授权在沙箱外执行后通过，更名后再次核对。未绕过真实网络、浏览器、负载或外部研究限制。命令有180秒外部监督及finally进程组清理，无遗留返回不等于独立OS进程树/FD审计。完整191文件基线、路径映射、旧红/当前源码、原始日志、包摘要及当前产物记录于`.cache/input-stop-validation.json`。

迁移涉及 Web、脚本 SDK、Rust、Cargo 和 CLI。复核覆盖执行器、Host 与资源收尾。自有版本保持0.1.0，历史启动/64KiB worker期限及事件129.5ms长尾失败继续开放；真实TLS/浏览器/低配与性能成本、正式身份/存储/恢复/隔离和M1出口仍待对应证据。

## 非网络规则回归的分离

2026-11-03，审查发现原net/tests.rs的18项测试混合了12项真实网络/Socket旅程与5项不创建socket的规则测试。既有非网络命令`cargo test --workspace --locked --offline -- --skip net::tests`同时跳过后5项，留下验证遗漏。变更前实际枚举事件lib仅纳入46项；分离后为51项，新增纳入恰好是net::rules_tests的5项，原net::tests的12项仍全部过滤。枚举只证明选择范围，未将其写成生产行为红测。

三项HTTP头/帧前缀/Cookie回归完整原样移至net/rules_tests.rs；既有会话与固定窗口测试在同处扩展，旧定义、私有head小夹具及无用导入从net/tests.rs删除。保留原网络测试路径，12项网络测试完整源码与原夹具逐字不变；net.rs仅增加cfg(test)模块声明，移除此声明即与本轮基线逐字相同。没有公共测试接口、测试路径代理或共享夹具框架。

| 现有规则旅程 | 实际核对边界 |
| --- | --- |
| 两主体登录→错误凭据→单主体替换→旧token退出→有效退出→重登 | 错误凭据不改变任一token、绝对期限、活动登记或关闭标志身份；替换只使对应旧token失效并置其关闭标志；旧token不能退出替换会话，有效退出后新登录可用 |
| 一主体先恢复→另一主体期限前/恰好期限/期限后→两主体重新登录 | 恰好到期即拒绝，另一主体仍有效；过期lookup不清slot或置关闭标志；后续登录恢复，退休token不能干扰当前两会话 |
| 固定窗口预算用尽→边界前拒绝→恰好边界恢复→跳过空窗口 | 每窗口只允许原预算，不积累突发额度；直接取窗口起点并传入显式单调时间，无sleep或负载 |

会话测试只使用内存登记及Arc<AtomicBool>合成关闭标志，显式手工模拟I/O owner释放旧登记；它验证替换/退出信号，不证明真实连接或Lease回收。实际I/O的到期检查与回收仍由原owner负责。此轮没有修改会话、HTTP、Cookie或限速的生产契约行为。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 变更前/后枚举 | 事件lib46→51项，差集仅5项规则；`.cache/net-rules/baseline-list.log`、`final-list.log`，不执行测试体 |
| 最终workspace非网络回归 | 默认并发、原期限及断言下171项功能＋1项文档测试通过，12项net过滤、1项独立性能忽略；`.cache/net-rules/rust.log`，5项规则已包含且只计一次 |
| 格式与静态检查 | 最终cargo fmt --all -- --check及workspace all-targets Clippy -D warnings通过；`.cache/net-rules/format.log`、`clippy.log` |
| 文档 | 66份Markdown检查通过；`.cache/net-rules/docs.log` |

相较前一切片166项功能通过，增加的5项来自既有测试重新纳入，不是新增5项产品能力；初始定向5项通过发生于最后1ns时间顺序修正之前，不另计最终通过数。最终workspace包含该修正。既有记录中的18项过滤统一明确为net::tests过滤，保留原通过数和证据版本；这18项当时包含本轮分离的5项纯规则。命令外层有180秒监督及finally进程组清理；记录的无遗留返回不等于独立OS进程树/FD审计。

核对 Host、票据和内存保护的所有权，以及 Engine、actor、迁移和单调时间，未发现新的生产阻断问题。完整185文件基线、源码/日志摘要、结构比较及检查状态见`.cache/net-rules-validation.json`。生产实现、依赖、六个参考包及策略不变，既有两份Release产物已核对不变，本轮未重建或进行性能测量；自有版本仍0.1.0。

真实TCP/TLS、浏览器、负载、低配设备及外部官方研究未执行，既有执行限制保持。历史64KiB worker超时、既有并行启动期限失败及事件p99为129.5ms的失败继续开放；本轮通过不定位或关闭它们。正式身份/存储/供钥/恢复/OS隔离、参考环境与契约出口仍待对应证据，M1继续。

## 管理输出工具的字节预算

Python工具ServerProcess的控制输出行预算为4096个原始字节，包含结束LF。唯一reader使用二进制有界readline；4095内容字节加LF合法，满4096字节无LF时已无法满足预算，返回`server_control_line_limit`且不等后续字节或EOF。空EOF为`server_control_closed`，不足预算的无LF残行EOF为`server_control_incomplete_line`；完整行随后严格UTF-8解码，坏编码或读取故障为`server_control_read_failed`，不暴露原始输出。CRLF计两个原始字节，4094内容字节加CRLF仍合法；单独CR不作帧终点。边界先于解码：满预算即使截在UTF-8字符中也为line_limit，短坏编码残行EOF先报incomplete。未满预算且输出保持打开仍可等待，原消费者等待期限保持。

ServerProcess统一创建二进制stdin/stdout，审批/管理写入同一bytes通道；reader只消费stdout并向原128槽字符串队列投递，严格UTF-8解码后只移除帧末LF及其紧邻的可选CR，保留其余首尾空白，使完整审批提示可以精确核对。EOF保留已完整排队的响应，其他失效终态沿原规则使通道不可用。ServerProcess独占进程组停止/回收、reader join及最终两管道关闭；不由reader跨线程close，不混用文本包装和buffer，不增加兼容模式、线程、队列或自动重试。此处为测试工具通道规则，不改变Rust管理协议、业务网络、SDK或正式宿主能力。

2026-11-03，旧生产实测红：文本stdout的readline(4096)按字符计数，先正常metrics及4095字节中文内容加LF后，服务分别写4096或4098字节无LF并保持输出打开，工具均先报当时旧工具码`lab_control_timeout`。测试先close/join原ServerProcess，再创建新ServerProcess读取metrics并close，所有资源和临时目录清理后才断言；两个故障分支的资源回收、正常metrics和精确合法行断言已通过，恢复读取已执行但其断言位于故障失败之后，不计为旧红恢复通过。实际红日志`.cache/lab-line-red.log`退出1，红测试源码当时另存`.cache/lab-line-red-test_browser_cleanup.py`，没有重造快照。旧文本读取仍有字符上限，本缺口不写成无界内存泄漏。

生产删除text=True及读取后的UTF-8回编码，管理写入显式bytes；统一MAX_CONTROL_LINE_BYTES，唯一reader在原始字节边界拒绝。测试将合成服务和回收断言提为共享夹具，既有EOF/ASCII满行/编码故障与新多字节旅程共用；饱和metrics伪流同步BytesIO，网络生命周期测试的部分stdin与PTY stdout同步binary。没有text/bytes兼容分支、stdout.buffer混用或新I/O框架。

最终真实旅程在两种故障的line观察之后、close之前记录`(process.poll(), stdin.closed, stdout.closed)`，清理后断言为`(None, False, False)`，证明超限终态在服务存活、两管道仍打开时给出。随后旧ServerProcess与新恢复ServerProcess均核对进程退出、reader停止、两管道关闭及ServerProcess释放owner；新ServerProcess正常metrics通过。1秒只用于测试观察，不增加生产读期限或OS硬实时保证。静态reader回归同时覆盖CRLF精确边界、满预算截断UTF-8、短坏编码/单独CR残行EOF、完整坏编码、队满/I/O故障、EOF前两条完整响应按序读取。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 新旅程定向 | 1项/两个故障与恢复分支通过，`.cache/lab-line-green.log`；早于最后owner状态记录补强 |
| 最终控制通道/清理 | 7项通过，`.cache/lab-line-cleanup.log`；覆盖最后owner状态补强，新旅程已包含 |
| 发生器/报告及饱和指标 | 12项通过，`.cache/lab-line-probe.log`；执行实际注入JS及有限时钟/虚拟socket，不开真实浏览器/网络，不是性能负载 |
| Python语法 | 改动4个Python文件py_compile通过，`.cache/lab-line-compile.log`；含仅类型适配、未执行的真实网络生命周期测试 |
| 文档 | 66份Markdown检查通过，`.cache/lab-line-docs.log` |

本轮共20项Python测试通过，0失败；定向1项不再累加，测试以ResourceWarning为错误执行。cleanup模块仅合成进程/匿名管道、Unix socketpair及未bind的socket，证书夹具在缺失文件处失败，未进入监听/握手。外层命令有180秒监督并回收其进程组，日志保留实际argv与cleanup返回；不将其扩大为任意OS进程树/硬期限保证。回归覆盖控制通道和饱和夹具。核对了调用方与所有权。生命周期类型适配未执行测试。命令、基线/红测/当前源码、日志与未变依赖/二进制摘要见`.cache/lab-line-validation.json`。

本轮只更新Python工具及测试，Rust/SDK/Web、参考包/策略及依赖未改，未重跑其检查或重建二进制；上一切片162项Rust功能＋1项文档测试保留原 [worker路径记录](startup-files.md#worker可执行文件的相对路径) 的范围。真实TCP/TLS、浏览器、网络生命周期测试及性能负载未执行，原执行限制保持；低配资格、历史worker超时、事件长尾、正式存储/恢复/隔离及M1出口继续开放。自有版本仍0.1.0，本次仅在本地验证。

## 控制输入满预算的及时拒绝

2026-11-03，复核控制输入的行预算与等待边界后确认：256字节上限包含换行，但原read_line在收满256个非换行字节后仍进入下一次select，保持打开的stdin会继续等待第257字节或EOF。此时已无法形成合法行，无须另加生产读超时。生产只在每轮原owner_exited检查后增加满预算拒绝，保留跨缓冲length+count检查及完整行返回，适配器不关闭共享stdin、不拥有后台线程。

255字节内容加换行继续合法，预算按UTF-8字节计；256字节无换行立即control_too_large，随后即使EOF也按超限处理，纠正原control_truncated分类。少于256字节的残行EOF仍control_truncated，空EOF、非法编码及owner退出优先继续沿原规则。这里“立即”表示观察到满预算后不再等待输入，不是OS硬实时或任意部分行的读期限；未满预算且无退出通知仍可等待。已有BackgroundThreads负责取得控制错误后发布停机并join两个owner，network→actor→control终态优先级未改。

测试先整理并复用原管理收尾helper：私有ControlEnd明确区分Eof、Quit、FullUnterminatedLine，保留正常metrics、两个owner的释放观察及旧双错误优先级；失败观察后先关测试writer、必要时发布shutdown救援，再直接join监督线程后断言，不以丢弃未完成句柄制造测试结束。原owner退出测试去掉20ms固定休眠，使用既有通道确认上一条metrics已消费，仍保持writer打开；不声称reader已进入select。旧helper和延时等待被直接替换，无兼容副本、生产测试开关或新框架。

旧生产真实红测退出101，`.cache/control-full-line-red.log`：同一输入先通过metrics和85个三字节中文加换行的精确合法行；再送85个中文加一个ASCII共256字节、无换行并保持writer打开，完成通知在1秒观察期实际Timeout。关闭writer救援后reader返回control_truncated并已join，随后才触发失败断言。新输入恢复操作在断言前已执行，但其断言未到达，不算旧红恢复证据。1秒只是测试观察期限，不能写成生产读期限。

修复后同一parser旅程在写端关闭前取得control_too_large，reader回收后新ControlInput正常metrics/quit/EOF。另一新增旅程使用真实BackgroundThreads及ControlInput、受控actor/network线程：先正常metrics，再写满256非换行字节且保持stdin打开，取得control_too_large；确认shutdown、两个owner释放与join，接着新运行metrics/quit成功。受控线程只替代后台工作，不运行Net::bind、真实TCP/TLS或应用worker；不是完整服务/业务恢复验收。现有完整行、截断、编码、预读和owner优先用例继续保护原边界，满行分支先owner的优先级由生产位置及这些独立回归复核，不声称动态控制了该分支中的精确并发时刻。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 控制输入 | 新parser旅程1项及全control7项通过，`.cache/control-full-line-green.log`、`control-full-line-control.log`；新旅程已包含于7项中 |
| 管理监督 | 全app5项通过，`.cache/control-full-line-app.log`；含新增满行停止/owner回收/新运行恢复，旧quit/EOF和后台失败优先级保留 |
| 非网络workspace | 最终161项功能＋1项文档测试通过，0失败；18项net过滤、1项独立性能忽略，`.cache/control-full-line-rust.log`；上述定向数量不重复累加 |
| 静态/构建/文档 | workspace格式、all-targets Clippy `-D warnings`及锁定离线Release通过，`control-full-line-format.log`、`control-full-line-clippy.log`、`control-full-line-release.log`；66份Markdown检查原日志`control-full-line-docs.log` |

验证覆盖解析器、移除休眠后的行为及监督工具。复核满行语义和所有权后修正了线程收尾。命令、基线/当前源码、日志、未变manifest/参考包及Release产物摘要记录于`.cache/control-full-line-validation.json`，执行限制单一登记于 [进度](../history/evidence.md#当前证据与未验证)。项目/SDK仍0.1.0，未改依赖、worker协议、SDK/Web/Python或参考包，没有新生产状态、线程、计时器或队列；真实网络/浏览器/负载、低配表现、历史worker超时、事件长尾与正式存储/恢复/隔离及M1出口继续开放。

## 事件入口输出与终态诊断

2026-11-03，先整理`app.rs`的输出职责：将含义宽泛的私有output改为write_stdout，使用fmt::Arguments短期借用stdout锁完成写入和刷新，审批/ready调用以format_args替换两处临时format字符串；响应同样保持原换行。旧函数和重复打印直接删除，没有兼容别名、跨crate输出框架、依赖或常驻资源。stdout失败原来已返回control_io，本轮保留该错误及“提示输出成功才读取同意”的顺序，不将其写成新增修复。

main原用eprintln报告错误，诊断通道失效可能使正常拒绝变成打印panic；现改为返回ExitCode，显式写入/刷新stderr，通道失效仍退出1，不向stdout回退。network线程删除net.run返回后的重复eprintln，保留原Result及shutdown发布，再由监督器完成两个join、沿network→actor→control优先级交主入口唯一报告返回终态。原重复打印在shutdown之前，故障可能掩盖真实网络错误，这一影响只经静态审查，本轮没有运行真实网络复现。原process::exit位于app::run返回之后，既有owner本来由监督器收尾；改用ExitCode不冒称修复已证明的owner泄漏。控制输入、后台退出端点及监督逻辑保持原实现。

复用`tests/startup.rs`原StartupDirectory和ChildOwner，夹具前缀统一为event-startup-test，同一运行器支持捕获或启动前确定断开的输出；补强超时kill错误处理，并在仍持guard时wait成功后才收集输出。新增一条7次真实CLI旅程：正常四次同意到受控worker失败→非法端口正常诊断及stderr断开→stdout与双通道断开→worker失败后的stderr断开→新启动恢复到同一预定worker阶段。故障码/marker业务断言前已回收这7次直接CLI；已断开的通道不使用自然为空的Output字段制造诊断证据。脚本worker写合成marker后exit7，所有尝试均在Engine初始化失败、Net::bind之前结束，恢复不表示listener或TLS服务就绪；marker只证明启动，回收仍由原executor所有权及监督测试覆盖。

旧生产定向红测实际退出101，`.cache/event-output-red.log`首个断言观察到非法端口配已断stderr的子进程退出101而应1；stderr读端已关闭，未捕获panic正文。其余6次已执行回收，但旧结果断言未到达，不能算已证实同类失败。最终`.cache/event-output-green.log`通过全部7次结果：可用stderr精确为invalid_port、control_io或worker_exited加换行；stderr不可写只核对退出1及仍可捕获的stdout；首同意输出失败无worker，worker已运行后的诊断故障保留相同审批输出，新尝试重新到达预定故障，夹具目录删除后不存在。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 新CLI旅程 | 最终源码1项/7次启动通过，`.cache/event-output-green.log`；正常/断管/恢复包含其中 |
| 启动与线程监督 | startup两旅程共21次启动通过，`.cache/event-output-startup.log`；该日志早于最后删除5处无信息量空通道断言，最终源码两项另由workspace重跑。app内部4旅程通过，`.cache/event-output-app.log`，涵盖后台错误/正常退出、半行输入、两个owner回收、错误优先级及恢复 |
| 非网络workspace | 最终源码159项功能＋1项文档测试通过，0失败；18项net过滤、1项独立性能忽略，`.cache/event-output-rust.log`；定向结果已包含，不重复累加 |
| 静态/构建/文档 | workspace格式、all-targets Clippy `-D warnings`及锁定离线Release通过，`event-output-format.log`、`event-output-clippy.log`、`event-output-release.log`；66份Markdown检查原日志`event-output-docs.log` |

复核启动夹具、后台流程及错误优先级。测试使用现有入口。命令、日志、基线/当前源码、未变manifest和Release产物SHA-256记录于`.cache/event-output-validation.json`。项目/SDK仍0.1.0，未改worker协议、SDK/Web/Python或参考包，本轮未重跑未变的SDK/Web。无真实TCP/TLS、浏览器、性能负载、外部研究或低配资格；输出成功不表示用户已看到，未加输出硬期限或操作回滚，M1及历史worker超时、事件长尾、存储/恢复/隔离继续开放。

## 不可用阶段的未知操作提示

先将Web回归的页面/模拟DOM、socket、可控时钟、会话Cookie及聊天handler夹具移到相邻 `sdk/ts/test/web-fixture.mjs`，`web.test.mjs`只显式导入并保留旅程/断言。辅助文件不匹配原 `test/*.test.mjs` 入口，不新增suite或框架。提取前副本`.cache/unavailable-web-before-extract.mjs`与最终fixture主体逐字相同；33个测试中32个body与提取前逐字相同，唯一后补为新断连旅程中的畸形通知/构造失败边界。原有不同草稿、修订、授权声明及等待边界没有合并或删除，旧夹具实现不再留在测试正文。

页面首次unavailable退役pending后，只剩已显示的未知请求号；原重复unavailable及failConnection仅从pending取号，都会将其覆盖为0。实际actor的stop app优先广播unavailable，随后拒绝排队输入并补单端不可用快照，可以产生合法的unavailable→rejected result→unavailable；此路径由代码静态核对，本轮不声称动态运行该actor交错或真实网络。页面现在通过同一个unconfirmedRequestId辅助函数只读当前pending，或当前仍有socket且处于unavailable时的展示请求号。状态仍由原pending/status负责，没有第二份未知状态、历史列表、重试、计时器或生产模块框架。

两份旧生产真实红测均退出1，日志`.cache/unavailable-state-red.log`及`.cache/unavailable-disconnect-red.log`。前者在正常登录/双页面消息、请求2首次不可用及迟到accepted已通过后，第二合法unavailable使ID实际0而预期2；后者在请求2不可用后首次close，同样实际0而预期2。测试在各自首个失败断言停止，恢复/替换和后续error/非法JSON等不算红证据；后补畸形通知及构造失败只归绿测。

最终两条旅程覆盖正常操作→待确认输入不可用→迟到accepted/rejected及重复通知，另一页面没有待确认操作时仍使用0；不可用后close/error/非法JSON/畸形重复通知均保留未知ID并沿原规则关闭。合法snapshot可结束旧阶段，新操作续接请求号；恢复、替换连接、退出/重登及同步构造失败不继承旧身份，旧帧和截止回调不改新草稿。输入/计时器释放且不重发，已确认操作不再被当未知。迟到rejected夹具使用合法stale_revision，不将它声称为精确plugin_disabled服务端序列；身份退役和结果忽略规则相同。只有VM和模拟DOM/传输/时钟逻辑证据，真实浏览器焦点、Cookie、网络及负载仍待当前版本验证。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| Web/SDK | Web33项、SDK49项通过，Web已包含于SDK总数；`.cache/unavailable-state-web.log`、`unavailable-state-sdk.log`。原32项扩展1条并新增1条，总数只增加1 |
| 类型/语法 | SDK及参考包类型检查、生产app.js语法通过；`unavailable-state-typecheck.log`、`unavailable-state-syntax.log`；夹具和测试另经Node语法检查及实际suite加载 |
| 非网络workspace | 157项功能＋1项文档测试通过，0失败；18项net过滤、1项独立性能忽略；`unavailable-state-rust.log` |
| 静态/构建 | workspace格式、all-targets Clippy `-D warnings`、锁定离线Release通过；`unavailable-state-format.log`、`unavailable-state-clippy.log`、`unavailable-state-release.log` |
| 文档/摘要 | 文档检查、命令、日志/源码/产物及机械提取摘要见`.cache/unavailable-state-validation.json`；原日志`unavailable-state-docs.log` |

对照故障回归核对状态所有权、合法服务端序列、退役及恢复。Rust/SDK公开源及Python源码未改，六个参考包重建后仍匹配原精确产物允许名单，未增加依赖或版本。真实网络/浏览器/性能及原受限外部资料请求未执行，新增函数和产物大小不证明低配性能，M1及历史worker超时、事件长尾、存储/恢复/隔离继续开放。

## actor 停机后的工作准入

actor原先仅在外层循环开头检查shutdown。start app的同步初始化期间，管理/网络owner可设置停机；初始化返回后，同一轮却仍会执行后续管理命令、poll_extension和邮箱命令。本轮复用原标志，在每条管理命令、扩展轮询前及邮箱等待返回后复核，观察到停机即跳到既有统一收尾。已准入同步阶段可以完成其原内部处理、提交、回复及发布；不承诺并发置位的原子准入、中途回滚或硬实时取消，具体边界由 [事件契约](../../contracts/host/events.md) 定义。

资源仍由原owner持有：actor释放已登记Client以废止连接，释放邮箱/控制receiver，再由Engine取消、清空和join扩展，保留原收尾错误。未执行Control的回复sender释放后断开；邮箱等待已取出的命令可能已计dequeued，观察停机后只释放而不dispatch，其余积压由Receiver Drop计discarded，守恒规则保持。没有新状态、线程、队列、取消框架、依赖或版本。

旧生产真实红测退出101，日志`.cache/actor-shutdown-red.log`：双端正常输入后，应用重启初始化受控阻塞，此时置停机并排入后续metrics和有效Input；Input使用确定的revision/inputRevision=4，实际应用调用5次而预期4次。该失败确认停机后新输入仍执行，红断言前已join旧actor、释放队列/计算owner并验证新双端actor恢复；其后扩展调用、Control和发布断言在红测未执行，不能算红证据。

最终同一条旅程复用有/无后续Control积压两种状态，分别经过管理命令前与扩展轮询前的检查：应用调用保持4次、扩展2次，只有已开始重启的control_ok与revision/inputRevision=4快照；后续Input不执行、不发布结果，积压Control断开。两种状态均核对登记废止、evaluator析构、输入/输出队列释放及守恒，再由新actor重新接受双端连接和合法输入。无Control变体是红测后的绿测补充；邮箱等待返回后的检查仅静态复核，没有生产测试hook或独立确定性动态覆盖。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 定向与actor | 新增1条旅程、全部7项actor通过，前者已包含于后者；`.cache/actor-shutdown-tests.log`、`actor-shutdown-actor-tests.log` |
| workspace非网络 | **157项功能＋1项文档测试通过，0失败**；18项net过滤、1项独立性能忽略；`.cache/actor-shutdown-rust.log`，上述定向结果不重复累加 |
| 格式/静态/构建 | workspace格式、all-targets Clippy `-D warnings`、锁定离线Release通过；`actor-shutdown-format.log`、`actor-shutdown-clippy.log`、`actor-shutdown-release.log` |
| 文档/摘要 | 文档检查及命令、日志/源码/产物摘要统一于`.cache/actor-shutdown-validation.json`，原日志`actor-shutdown-docs.log` |

复核范围包括生产代码的所有权、针对性回归和 SDK/Web。调度边界已改变，本轮受既有执行限制未运行网络、浏览器或性能负载，新增检查的成本、低配与其他平台资格仍待验证；SDK/Web/Python及参考包未改未重跑。事件整体契约仍Draft，自有版本保持0.1.0，历史worker超时、事件p99失败、存储/恢复/隔离及M1出口继续开放。

当时发现的页面未知请求号问题已由 [后续切片](#不可用阶段的未知操作提示) 修复；不将其新结果回填为本切片原有证据。宿主CLI标准打印宏在输出失败时panic的低影响候选仍未通过实际故障测试，继续按明确I/O终态处理，不扩大为授权或回收漏洞。

## 应用可用性通知与恢复

修复公开管理流程中的漏通知：应用停止后，周期检查把actor局部不可用观测设为true；随后start app已经恢复并广播快照，却没有更新该观测。若应用授权在下一次周期检查前自然到期，后续检查始终认为双方已知不可用，不再通知。应用授权始于Engine创建，会话始于之后登录，因此客户端仍在线的情况可达。原提交授权仍拒绝操作，问题是空闲页面可能保留过期输入；停用后的下一次周期还会重复广播相同不可用。

actor将既有局部值明确命名为last_broadcast_unavailable，只由全体广播返回的实际观测更新。应用启停、输入/扩展成功提交及周期到期四处路径共用一次Engine.view结果；各主体保留独立requestFloor，视图只借用，不复制或续期。Connect和请求拒绝的单端快照不改变全体观测；周期不把未发布的结果当作已通知。fanout从取得共享视图/授权结果前计时，继续涵盖该检查、构造、序列化与入队；未为重构把检查移出成本统计。无新增依赖、视图缓存、线程、定时器或发布/API版本，项目和SDK保持0.1.0。

两条新增旅程使用真实actor、Host与有界队列，只替换计算evaluator：双方正常提交→停用双方各一次不可用→跨周期无重复→失败管理/metrics/扩展操作无广播→恢复快照→新输入；双方正常提交→停用并跨周期→显式恢复及新输入成功→自然授权到期双方各一次不可用→再跨周期无重复→过期及重复请求拒绝且执行次数/修订保持→owner和队列回收→新实例正常运行。自然到期使用2秒授权、约1.25秒停用观察和3.3秒通知截止，重启先明确成功，约750毫秒的恢复窗口受本机调度影响；不改Host期限、不增加生产假时钟，不是硬实时或低配设备证据。单端发送不污染全体观测由静态交叉复核确认，未增加该边界的自然到期窄窗口测试。

旧生产在短TTL旅程实际退出101：正常重启、新输入及双方修订5快照均已通过，随后等待自然到期通知超时；停用期间的旧重复先消费，不能掩盖漏通知，原始日志`.cache/availability-publication-red.log`保持不变。修复后两条定向和全部6项actor回归通过；计时覆盖修订后最终workspace重新验证，其中包含全部新增旅程。

| 当前检查 | 实际结果与日志 |
| --- | --- |
| 非网络功能 | workspace **152项功能＋1项文档测试通过**；18项net明确过滤、1项独立性能忽略；`.cache/availability-publication-rust.log`。新增2项和actor6项已计入，不重复累加 |
| 定向 | 两条新增旅程通过，`.cache/availability-publication-tests.log`；全部actor6项通过，`availability-publication-actor-tests.log`；定向Clippy见`availability-publication-target-clippy.log` |
| 格式/静态/构建 | 最终workspace格式、all-targets Clippy `-D warnings`及锁定离线Release通过，分别为`.cache/availability-publication-format.log`、`availability-publication-clippy.log`、`availability-publication-release.log` |
| 文档与摘要 | 当前65份Markdown检查及命令、日志SHA256、源码/产物和未测范围统一于`.cache/availability-publication-validation.json`；文档原始日志`availability-publication-docs.log` |

Release宿主1,808,688字节、SHA256 `44c104ba53d7dcfbcf26be9572785e05e3e48d606f3b61b3974d47ed722d5881`，与上轮相同；事件程序2,105,552字节、SHA256 `4c4885217c77bea5e32353ef2313eeb91cdba9f27f191802f31f5d12d042fd3d`，大小相同、摘要已变。事件驱动源码摘要`de0aec0499f722d26d1b23631bdbd8c07b8a72d838b0bf3145efe48d69fd87f7`，worker基准摘要`3e324a286181fdeee2e8478dcc369e1e379ec7016e76a08c1d4050fe6734c714`；仅调用摘要函数，未运行负载。六个参考包的精确摘要/字节数及策略匹配保持，大小或摘要不证明CPU/RSS/延迟/低配性能。

修复前后均执行针对性测试，并核对标准库行为、计时与契约，未发现阻断问题。SDK/Web/Python源码未改未重跑，未新增第三方版本或官方安全公告核查；真实TCP/TLS/浏览器、性能负载及受限外部资料请求未运行，也未改换入口。事件整体契约仍Draft，M1/F-04、历史worker超时和事件p99 129.5ms失败继续开放；正式身份、持久化/密钥恢复、OS隔离和参考端验收仍待取证。

## 扩展启动的应用可用性

本轮修复当前固定应用/可选扩展关系中的管理缺口：主应用停止后，受信管理仍可将已经停止的扩展重新启用并返回control_ok。原投递及提交校验能拒绝非法调用，没有证据表明旧实现存在权限绕过；这里修正的是启动成功条件，避免尚不可用的应用被当作可用依赖。

`start extension`保留扩展缺失/已启用的原拒绝顺序，随后复用Engine.view检查主应用当前AppHandle授权和已成功提交的初始化视图，最后才调用Host.enable核对扩展自身授权。失败在扩展状态/代次变更前返回实际错误，不分配新worker、不执行应用或改变状态/修订/事件号，不清理或复活原在途/排队owner。合法视图中的input:null仍允许启动通知消费者。应用恢复不自动启用已停止扩展；显式启用后旧票据仍被拒绝，只有新事件继续。

新增两条完整旅程：正常扩展调用→保留在途及排队→stop app/extension→重复尝试启动明确plugin_disabled且各状态和原线程身份保持→恢复app但扩展仍停止→显式启动→旧pending拒绝、新调用恢复；正常调用→应用停止/撤权→重新批准并仅通过真实Host启用插件→尚未初始化view时明确application_unavailable→正常start app及扩展后恢复。后者使用受信组合层的Host真实状态转换，不声明正常CLI已有制造该中间状态的入口。另核对extension_unavailable/extension_already_running原优先级、input:null可启动和拒绝时无新evaluator调用。自然TTL沿原Host授权链复核，不使用短sleep制造脆弱的到期测试。

旧实现上的测试复现后，补全了回归用例。集成验证时临时仅移除新增的view检查，对最终两条测试重新运行精确旧行为，两项均实际返回Ok而预期plugin_disabled/application_unavailable，退出101，日志`.cache/extension-activation-red.log`。正确检查在finally恢复，随后定向及workspace重新验证。此证据只验证这条启动检查，不将未通过的暂存实现当作最终构建；最终命令、日志SHA256、源码/产物及未测范围统一于`.cache/extension-activation-validation.json`。

| 本轮检查 | 实际结果与日志 |
| --- | --- |
| 引擎定向回归 | 25项通过，含新增2条完整旅程；`.cache/extension-activation-tests.log` |
| workspace非网络回归 | 150项功能＋1项文档测试通过，0失败；18项net过滤、1项性能忽略；`.cache/extension-activation-rust.log`。定向25项已计入，不重复累加 |
| 格式与静态检查 | workspace格式及all-targets Clippy `-D warnings`通过；`.cache/extension-activation-format.log`、`extension-activation-clippy.log`；定向Clippy见`extension-activation-target-clippy.log` |
| 构建 | 项目CARGO_HOME、锁定离线workspace Release通过；`.cache/extension-activation-release.log` |
| 文档 | 65份Markdown必需文件与支持的本地链接/锚点通过；`.cache/extension-activation-docs.log` |

engine/tests.rs 中的故障与恢复测试覆盖原问题。复核核对检查顺序、所有权、调用与通知边界，未发现阻断问题。本次为内部复核，事件整体契约仍为 Draft，本切片不关闭M1出口。

本轮只增加显式管理启动路径上的一次既有view检查，不增加常驻状态、依赖图、注册表、后台任务、重试、第三方组件或线字段；view借用原视图，授权检查产生并立即释放原CallTicket，不能描述为零临时分配。输入/投递/执行热路径不新增工作；实际CPU/RSS/延迟与低配成本未测量。项目和SDK仍为0.1.0，参考包及允许名单未变；SDK/Web/Python源码未变，本轮未重跑其测试、独立CLI探针或Release性能目标编译。当前构建产物与源码摘要见验证记录，不能由体积变化推断运行成本。

依赖设计的官方网页/论文读取在沙箱内因DNS受限失败，随后VSCode官方文档的联网升级请求被用户拒绝；未再换入口读取相同资料，也未取得可引用的新来源。本轮未冻结通用依赖设计、未采用新第三方技术或声称完成维护/安全公告核查，相关研究留待后续。真实网络/浏览器/负载及低配设备未运行，原执行限制与历史worker超时、事件129.5ms失败保持，正式存储/恢复/隔离及M1整体仍未验收。

## 扩展调用的输入前提

本轮明确收紧Draft事件契约：扩展可调用的目标仍是应用当前公开input，因此客户端与扩展使用相同的新鲜度规则。此前扩展只对当前action及字节预算校验，未保存触发事件时的输入前提；同名声明改变后恢复，或view1展示内容改变后，旧生成结果仍可能执行。原应用/扩展授权检查成立，本轮不将此差异写成已证实的权限绕过。

Delivery在应用状态/视图及两个修订提交后、事件入队时保存revision/inputRevision；排队不刷新。Engine提取客户端原有校验为一个私有方法，非null扩展调用在原应用/扩展授权及输出结构/字段检查后复用：token必须相同，view1还要求完整revision相同，view2仅text/items变化仍允许。失败返回现有stale_revision，经既有扩展诊断计数并保留最近静态码，不执行应用，不推进state/view及修订；事件号现统一取候选修订，不再单独维护计数。通过后仍检查当前公开input、领域规则及最终授权。

通知启动不依据调用前提提前丢弃事件；授权有效的消费者仍可返回invocation:null，不产生新调用或前提失败，原撤权/停用校验保持。只增加每个有界Delivery的两个u64快照，没有第二份修订权威、token刷新、重试、注册表、线程、依赖或线字段；Engine串行独占状态，检查与apply之间没有其他应用提交。参考聊天已选择追加型view2，无需修改包、SDK类型或允许名单；需要全部排队追加成功的测试fixture明确选择view2，默认严格视图仍保留。

三条完整旅程覆盖：正常调用后保留在途及排队通知，分别改变同名声明、预算、视图版本、移除入口，以及改变后恢复原声明，旧调用拒绝且新事件恢复；同token下严格view1展示变更拒绝、view2展示变更允许；前提改变后合法null继续消费，而真实授权变更仍先拒绝、重新批准后恢复。测试核对应用执行次数、原状态/视图/两个修订/事件号、队列清空和既有诊断，未直接篡改生产修订制造通过。

旧生产定向执行三条旅程得到两项失败、一项通过，退出101，日志`.cache/extension-preconditions-red.log`：旧调用实际成功而预期stale_revision，分别检出声明与完整视图前提差异；null/授权旅程原已通过。没有以编译失败或模拟断言代替行为红测。最终检查、源码/产物及未测范围记于`.cache/extension-preconditions-validation.json`。

| 本轮检查 | 实际结果与日志 |
| --- | --- |
| 引擎定向回归 | 23项通过，其中3项新增完整旅程；`.cache/extension-preconditions-tests.log` |
| workspace非网络回归 | 148项功能＋1项文档测试通过，0失败；18项net明确过滤、1项独立性能忽略；`.cache/extension-preconditions-rust.log`。定向23项已计入，不重复累加 |
| 格式与静态检查 | workspace格式及all-targets Clippy `-D warnings`通过；`.cache/extension-preconditions-format.log`、`extension-preconditions-clippy.log`；事件包定向Clippy见`extension-preconditions-target-clippy.log` |
| 构建 | 项目CARGO_HOME、锁定离线workspace Release通过；`.cache/extension-preconditions-release.log` |
| 文档 | 65份Markdown必需文件与支持的本地链接/锚点通过；`.cache/extension-preconditions-docs.log` |

用实际应用输出和恢复流程替代测试中手动改写 view 的做法。复核覆盖客户端行为、捕获时点、错误顺序、有界成本及 SDK 契约，未发现阻断问题。代理属于同一协作任务，不是独立安全审计。事件整体契约仍为Draft，局部审查不关闭真实网络或M1出口。

Release宿主为1,808,688字节、SHA256 `44c104ba53d7dcfbcf26be9572785e05e3e48d606f3b61b3974d47ed722d5881`，与供钥切片完全相同；事件程序为2,105,552字节、SHA256 `88ad604e7214cfa5ca3e598eca7f19753c32781754725790567cfee1cf890643`，增加16字节。事件驱动source摘要为`892b852bfb53e87dd53fca36ce410af4de0f9e4019f39a2d7186509347af5bf2`，worker基准为`f47617e24bb8d96b6a4ecfc17dd7c5a185b577b4d7ecb34b097c064d2094fa4f`；仅调用摘要函数，未执行负载。大小与摘要只记录产物身份，不能推出CPU/RSS/延迟或低配成本。SDK/Web/Python源码、依赖版本及参考包未改，本轮未重跑对应测试、独立CLI探针或Release性能目标编译；自有项目和SDK仍为初始0.1.0，本轮不递增发布或API版本号。

本轮仅收口M1核心事件组合，不实现业务插件或通用依赖系统。依赖设计另行参考成熟项目、官方设计资料及相关论文评估；本轮没有新增外部技术或发布/维护/安全公告核查。真实网络、浏览器、负载及低配设备未运行，原执行限制和历史worker超时、事件129.5ms失败继续保留；M1及F-04仍未整体验收。

## 运行与检查入口

```sh
npm --prefix sdk/ts test
CARGO_HOME="$PWD/.cache/cargo" cargo build --workspace --release --locked --offline
python3 -m scripts.checks.workspace
```

双浏览器报告使用下列历史命令，当前仓库的服务端性能入口见[组合验证](../verification.md#已实现非gui参考通路的组合入口)。

```sh
python3 scripts/check_server_browser.py --browser BROWSER_EXECUTABLE --server target/release/ekdys-server --worker target/release/ekdys-worker --messages 1000 --profile standard
python3 scripts/check_server_browser.py --browser BROWSER_EXECUTABLE --server target/release/ekdys-server --worker target/release/ekdys-worker --messages 20 --profile stress
python3 scripts/check_server_browser.py --browser BROWSER_EXECUTABLE --server target/release/ekdys-server --worker target/release/ekdys-worker --messages 20 --profile soak
```

首次按Cargo.lock获取依赖。网络测试需允许回环TCP；浏览器验证需由`--browser`显式提供经验证的Gecko可执行文件、OpenSSL与允许启动临时profile，不猜测固定安装目录。相对或裸文件路径按调用cwd固定，不隐式搜索PATH；缺失/不可执行时在证书、进程或socket前拒绝，帮助/错误参数不执行测试。环境拒绝时按实际权限记录未验证，禁止关闭证书校验。统一检查不自动启动浏览器，也不把单元测试当浏览器结果。

手工来源启动：`ekdys-server --serve CERT_PEM KEY_PEM CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_CONFIGURATION_HASH WORKER_EXECUTABLE APP_PACKAGE [EXTENSION_PACKAGE]`，只有显式路径、独立非秘密公钥及当前配置预期摘要进入argv，运行期不依赖原源码目录。`credentials.json`只接受[M2签名封套](../m2/bootstrap.md)，验签后的payload明确绑定一个独立管理员及两个业务主体ID/校验值，启动先完成[管理员随机挑战认证](../m2/control-auth.md)，ID及存在的64位小写hex校验值各自唯一，显式null表示该主体的引导凭据撤销，见[M2配置撤销](../m2/credential-revocation.md)；生成方式及旧数组拒绝见[启动记录](startup-files.md#引导凭据的单向校验值)。原始32字节随机登录令牌仅在受信内存及登录请求中使用，不能把摘要当令牌登录；私钥与校验值文件Unix权限不得对组/其他用户开放。当前应用加参考扩展需要四次stdin yes，省略扩展参数只显示应用的一项同意；拒绝不会静默授予，给出但损坏的扩展不会静默忽略。`EKDYS_SERVER_PORT=0`默认由系统分配，仅监听IPv4回环，终端输出ready后以`https://localhost:<port>`访问。CA/私钥/校验值从外部注入，程序不修改全局信任。旧四路径及旧原始令牌数组均已删除，旧报告中的命令与产物只表示当时版本，不作为当前接口的运行说明。

受信管理命令：`stop/start extension`、`stop/start app`、`approve app`、`approve extension subscribe|read|invoke`（每项重新明确同意）、`revoke read|subscribe|invoke`、`revoke session <subject-id>`、`revoke credential <subject-id>`、`status`、`metrics`、`quit`。start不重新授予，approve只授指定一项且不启用；session撤销保留引导凭据，credential撤销另阻止该秘密在当前进程重登。凭据恢复须更换启动配置并显式新启动，不能称持久撤销。页面仅登录/输入/查看/退出，无管理权限。刷新/重登后的新操作从宿主提供的requestFloor后分配号，不自动重发未知操作。

## 测试工具与测量边界

浏览器脚本创建临时合成CA/私钥、引导校验值文件和两个隔离profile，原始合成登录令牌只在内存保留；只向这些profile导入CA，`acceptInsecureCerts:false`，不改变系统keychain。应用流量走正常验证的HTTPS/WSS。**Marionette 自动化控制使用未加密的回环 TCP，会传递临时测试凭据和合成数据；它不是应用协议，也不能用于真实账号/内容的验证环境。** 不声称所有测试工具的TCP已加密。临时私钥仍为权限保护的可读私钥文件，校验值也未加密；本轮消除原始令牌文件不等于完成产品密钥管理或全部机密数据静态保护。

当前本机 Zen 1.24b/Gecko 159 通过 `MOZ_REMOTE_ALLOW_SYSTEM_ACCESS=1` 显式允许测试控制上下文导入临时 CA；该值只放入本次 Browser 子进程的环境副本，父进程环境不变。已删除无效启动参数，不保留旧参数回退；单隔离 profile 验证 chrome/content 切换、证书校验开启、正常回收与临时目录清理后，再运行双端流程。它是测试工具授权，不给应用或插件额外权限。

`Browser.wait`在条件返回成功前复核同一个单调时钟截止；恰好到期或迟到的真值均以`browser_condition_timeout`拒绝，控制调用错误原样传播。同步driver调用仍受其既有脚本/socket行为约束，外层等待不能中断已阻塞调用。2026-11-05原实现真实定向回归在到期/迟到真值两子场景失败；修复后正常等待→到期/迟到真值、迟到假值、原错误传播→同browser新等待恢复的旅程通过，已含于完整工具回归和M1检查，不称生产延迟优化，证据见`.cache/m1-closeout-ready/browser-wait/validation.json`。

启动报告字段统一为`server_setup_to_ready_seconds`，覆盖生成合成凭据校验文件、创建进程、管理输入和观察ready的整个准备区间。旧`server_process_to_ready_seconds`及内部旧名称直接删除，无兼容别名；历史报告保留原字段和数值，但同样不能解释为纯Popen→ready或OS冷启动耗时。现有初始化至多读取八行，每行30秒，不宣称整个启动只有30秒硬期限。

测量定义：两个会话、负载阶段一个发送主体/一个对端观察者、扇出 2、扩展停止后测应用通路；1,000 条 UI 探针在两个主体间交替发送。记录计划发送、实际启动、发送端确认的内存接受、宿主提交增量、拒绝、未知、另一端首次观察、接受但未观察及重复。延迟从计划发送到对端观察；生成器迟到另报。标准 16/s×10s，极限 256/s×5s，持续 16/s×60s；这些是探针条件，不是业务 SLA。每活动 WS 固定窗口 32 个完整数据消息/控制消息每秒的保护可在极限负载关闭连接；发生器保持全部计划项，最多每秒重连一次、总尝试有界。取得新快照后只发新操作，未知不换号重试，关闭期间计未启动。每个计划秒都须有实际启动，否则检查失败；这项规则不表示实际持续到达计划速率。

250ms `ps -S` 采样服务器与活子进程；CPU 含已回收 worker，负载加有界排空的累计 CPU 除以实际墙钟时长得到平均单核占用，单核为 100%；另记录空闲一秒 CPU。RSS 可能重复计算共享页并漏短命 worker。扩展队列峰值取实际计数；actor/连接出站在实际增删的锁边界记录精确深度、组峰值、单队峰值、满载与释放计数，仅从受信 stdin 获取。

新增 `application_execution`、`pipeline`、`network` 及两组队列的 `wait`；完整字段与计时边界由 [分层契约](../../contracts/host/events.md#分层成本与受保护负载) 单一维护。报告保留前后原值、count/total 增量、窗口均值与进程寿命 max，不对 max 相减，不把相互嵌套的 dispatch/应用耗时相加。严格检查字段、u64 非布尔整数、累计单调、时间关系、队列容量和未饱和守恒；饱和明确标记，不能据此给出精确均值。网络与队列各自一致，实时快照不承诺全局原子性；仅在无其他业务、已排空的负载窗口核对分层输入关系。每份报告记录源码与两二进制 SHA256，各报告只适用于对应的构建。

本参考验证的 standard/soak 须全部计划项启动、确认、内存提交并被对端观察，未知/拒绝/未启动/关闭均为零，保护与满队增量为零；同时检查p99≤25ms、最大≤100ms、采样峰RSS≤16,384KiB、平均单核CPU≤10%，并单独记录20 ms 优化目标。旧100ms p99报告保留原门槛与身份，不作为当前标准。stress 则必须实际观测到 `message_rate_rejected>0`，且其他接入保护、入队失败与满队增量为零；逐秒施压、完整记账、已接受消息观察及显式新操作恢复仍须通过。仅由 actor 实际记录的 `session_closed` 可以解释在途连接防线拒绝，其他宿主拒绝即使结果随连接关闭丢失也判失败，不能藏在 unknown 中。连接全部错误终态由 connection_failed 聚合，本轮须与实际消息限流次数相等，未单列的 I/O/协议故障同样不能漏报。这些是M1 Pro合成参考预算，未定义低配最低支持或正式业务SLA；失败时不能静默放宽。

## 已执行的回归与修复

2026-11-03认证等待/取消切片的一次历史完整 `python3 -m scripts.checks.workspace`，在允许真实子进程和本地回环 TCP 的环境退出 0：**146 项 Rust、41 项 SDK、32 项 Python** 通过；1 项独立性能用例按设计忽略，由独立入口运行。Rust doc-tests、格式、Clippy all-targets `-D warnings`、类型检查、CLI/TS/JS 探针及 58 份 Markdown 检查通过。该版本 SDK 包含基础 7、组件 5、事件/应用 4 和 Web 25 项；Python 包含进程组清理 8 项、发生器与报告 13 项、浏览器工具异常回收与控制通道 6 项、真实服务生命周期 3 项，以及认证测试代理实际 TLS 故障/回收 2 项。完整输出在 `.cache/auth-final-check-m1.log`；前一诊断与生命周期切片日志分别保留为 `.cache/extension-diagnostics-check-m1.log`、`.cache/shutdown-check-m1.log`。后续等待/停机切片的可运行检查和网络取证缺口另列于下文，旧全检结果不作为当前源码全检通过。网络检查需沙箱外回环权限，未通过关闭证书校验处理环境限制。

独立事件包覆盖引擎、net/TLS文件、queue、actor、timing、控制输入、线程监督/凭据及启动CLI，此前启动配置切片的非网络回归见 [启动配置记录](startup-files.md#worker可执行文件的相对路径)，当时18项net::tests明确过滤；当前验证见 [非网络规则分离记录](#非网络规则回归的分离)，以下真实TLS描述属于前轮各自版本的已有证据。引擎覆盖 36 组视图样例、整数规范化、双主体/扩展共享输入 token、view1 严格修订、输入变化/撤回/重启不复活、旧协议/未来修订、失败保态、重复请求、扩展故障/反馈/撤权和连接失效提交拒绝。actor 新旅程同时覆盖计算故障与合法候选在途关闭，后者才增加 session_closed；无效主体返回 unavailable，移除伪造请求号上限的默认值。net 含真实 TLS 1.3、错 CA/hostname/Origin、会话、WSS 收发/退出、连续空分片期间撤销、慢滴绝对截止及 partial TLS 停机收尾。新增正常输入→速率关闭→新连接→二进制协议失败→再次重连恢复，并在全部 owner join 后核对两个错误终态，避免把未单列的错误静默忽略。真实 actor 邮箱满载仍达到 32 槽后关闭，清理后 health/新 WSS 恢复；真实慢消费者仍受写期限和单队 8 槽约束。

队列回归覆盖 FIFO/满队、释放/断开、共享 QueueMetrics、并发守恒、等待样本与锁外析构；Timing 覆盖零/不足微秒、转换限制及饱和。发生器测试运行实际注入 JS，以有限时钟/WS 夹具验证完整五秒计划、有界重连、floor 跳变后的单调 ID、不重试未知、显式恢复、非法消息、空发送秒失败和队列/阶段快照失败；正常轮缺一项、预算缺失/超限、对端关闭或未观察的接受均不能通过。新增的完整过载夹具明确复现并阻止“应用失败结果丢失，被 unknown 隐藏”及未分类连接失败。合法连接防线计数不能冒充应用错误；不将合成夹具写成真实浏览器或执行器证据。

受信管理快照扩展后，合法饱和 JSON 可超过原 2KiB 单行读取预算；工具原扩为4KiB预算，本轮 [字节读取](#管理输出工具的字节预算) 将其落实到原始字节分帧；通过实际ServerProcess reader保留完整响应及精确u64，未保留旧schema、文本流或旧读取回退。指标采集不执行应用或广播，静止点连续 metrics 全值一致；接收端释放积压继续记 discarded，不作为零等待样本。

本轮补齐真实 TLS/WSS 故障链：Close 应答写出后释放 lease，同 Cookie 可新建连接；会话锁 poison 返回固定 503，旧连接与队列回收后原实例保持拒绝，新独立实例恢复；连接线程 panic 无需外部 shutdown 就停止接入并 join；HTTP 头/体 I/O 故障与明确协议拒绝分别计数，随后正常登录收发。随机源错误已有独立 503 分支，但未增加生产注入接口，其失败恢复未作实测声明。actor 的既有双客户端旅程增加静态管理失败后继续操作，以及真实 evaluator panic 后 shutdown、全部连接废止、扩展资源释放和队列归零。

工具回归覆盖正常退出 0/7 后遗留后代、完整回收与新命令恢复；控制读取 EOF、坏编码、超长/残缺行、队满立即形成明确终态，不再等到通用超时。EOF 前已完整排队的响应仍按顺序读取。所有改动复用既有有界通道，无新增后台线程或无界诊断。

慢端第一次断言失败来自测试观察顺序：Receiver drop 的 Disconnected 早于 Lease 设置 close。改为同一绝对测试期限内等待 close 后复测通过，未放宽业务预算或据此虚报生产期限漏洞。实际生产修复包括 macOS accept 非阻塞继承、TLS 停机返回终态错误而非被库重试的 Interrupted、未授权拒绝时释放会话锁再网络写、执行中退出/到期的最终提交检查、扩展复用公开动作/输入预算、刷新请求号下界、错误结果数值 ID 关联和退出未知结果呈现。

## 后台退出与管理输入收尾

已确认的缺口是 actor/network 退出后，主线程仍可阻塞于保持打开的 stdin，导致已失败服务不能完成回收。旧 Release 在真实网络 `accept` 故障后保持 stdin 打开超过5秒仍未退出；故障后的 quit/EOF 不能作为自动收尾通过证据。当前直接删除旧 StdinLock 读行路径，审批与管理从第一字节复用同一个私有 ControlInput，保留固定256字节预读缓存和256字节栈行预算。

app 在启动前创建两对 UnixStream，后台 owner 各独占一个端点至退出，主线程持对应读端并同时 select stdin。正常返回、错误或 panic 展开均以端点 EOF 唤醒等待，无通知写入、stdin 副本、新线程或周期唤醒。退出优先于已预读命令，部分行不在退出后执行；主线程设置停机，分别 join 两个 owner，再按实际网络错误、actor panic、控制结果的顺序返回。管理回复断开立即报 control_unavailable，超时仍为原3秒 control_deadline；worker、VM、TLS 和写截止不变。非 Unix 入口明确报 control_unsupported，未声称全 Unix 平台支持。

Rust 管理入口8项回归包括6项控制输入和2项监督流程。监督流程从两条正常管理命令开始，在 stdin 保持打开／半行时分别触发 actor panic、网络错误、网络 panic 或后台意外正常退出，共8种交错；超时结果在释放输入写端前取得，核对停机、两个 owner 析构与真实错误。控制输入覆盖同批审批/管理、多字节与256/257字节、残行/非法编码/EOF、任一 owner 与同时就绪优先，并实测 /dev/null。监督夹具只控制线程交错，未触发真实 JS 故障。

新增3项真实 CLI 回归先完成四项批准、metrics 和验证 CA 的 HTTPS health，再让测试子进程在 RLIMIT_NOFILE=16 下保持7条已由指标确认接受的未完成 TLS 连接，额外连接触发实际 accept 故障。分别保持 stdin 空或半行，在 ServerProcess.close 前核对自行非零退出、stdin 写端仍打开、进程组无成员、reader EOF、端口与持有 socket 关闭，随后新实例正常操作。另以默认 canonical PTY 完成批准、metrics、quit，master 保持打开也退出0。该故障测试没有刻意保持 worker 在途；真实 worker 取消与扩展 join 仍由各自回归验证。统一检查在 Python 前锁定离线构建全部二进制，缺产物明确失败。

2026-11-02该Unix私有输入切片引入锁定nix 0.31.3，禁用默认特性，仅启用poll（其中提供安全select/FdSet）及read；不放宽workspace unsafe_code=forbid。当时它取代手写系统调用和不可取消的输入线程，仅进入独立事件包。2026-11-04[包文件打开](package-admission.md#包文件打开与句柄复核)复用同一版本的Unix平台常量，版本统一由workspace维护，故当前包模块及其CLI调用方也有该依赖；core仍不导入。许可证MIT，最低Rust 1.69，官方包CHANGELOG记录2026-05-11维护版本；原Cargo.lock增加nix与构建依赖cfg_aliases 0.2.2，libc/bitflags已由网络树使用。该历史切片的体积与运行成本见本页实测及[空闲资源](performance.md#空闲资源与低配置边界)，不外推当前产物。

2026-11-02 从 [官方安全公告 API](https://api.github.com/repos/nix-rust/nix/security-advisories) 取得空列表；[RustSec nix 目录](https://github.com/RustSec/advisory-db/tree/main/crates/nix) 有 RUSTSEC-2021-0119，getgrouplist 越界问题修复范围含 >=0.23.0，本次0.31.3且未启用该接口。核对本地官方下载包的 Cargo 元数据、CHANGELOG、LICENSE 及锁定校验值；本次 crates.io 元数据刷新返回403，上游 releases/latest 返回404，不能据此宣称最新版本或完整安全审计。早先下载/版本核对结果不替代发布前重查，未引入早期考察的其他系统调用库。

## 运行期失败与宿主期限诊断

2026-11-04 核对运行链路发现，启动错误虽已保留ServerError，运行期dispatch/control及扩展join仍会过早取静态码：应用没有最近失败观测，扩展只保存字符串，宿主期限报告因而丢失。本轮直接复用既有固定大小ServerError，删除扩展旧字符串表示；应用apply与扩展投递各保留最近一次完整失败，受信metrics序列化为null或`{code,deadline_report}`，普通错误的报告显式为null。详细范围和保留语义由[事件契约](../../contracts/host/events.md)维护，不增加第二套错误模型。

apply仅增加一次结果包装，原执行/校验/提交体移入apply_inner而保持顺序；扩展私有完成路径保留原错误，poll及收尾在记录后才取静态码。扩展调用应用失败可以在两个范围保存同一错误，扩展诊断不代表必然来自扩展worker。成功不清空最近失败，新失败整体替换；正常取消、迟到成功及清队列保持原规则。Engine仍独占诊断，InFlight仍独占取消/join，不增加线程、锁、定时器、重试、历史列表、依赖或版本。公开WSS/SDK及管理操作结果继续使用原静态码；停机后Engine被释放，未增加CLI完整报告输出或跨重启保留。

新增两条完整Engine旅程，覆盖正常输入、期限、坏输出、执行错误、提交时连接失效、应用显式重启、扩展调用应用、panic、撤权、逐项重新批准及新操作恢复，并在未poll结果时验证期限、正常取消和panic的显式join收尾，最后新Engine不带旧诊断。应用首个期限来自真实executor和一个自行STOP的直接shell child，测试采用80ms父期限；比较同次返回错误的完整报告，不固定OS调度下的观察阶段或EOF/退出标志，也不把该合成进程当成真实JS或历史1秒期限复现。其他报告数值由受控evaluator注入；授权、提交、队列及线程收尾走实际Engine。没有独立PID/FD审计，直接child由既有executor回收。

旧生产运行最终新增旅程的早期版本时退出101，2项失败：完成后续恢复/收尾后，应用诊断为null、扩展仍为字符串。绿测前仅迁移既有11处Some(code)类型断言、格式化并删除真实报告的三处固定阶段/标志假设；未改期限或诊断相等判定。最终两旅程通过，已含于事件库79项非网络功能；16项真实网络过滤。原有双客户端actor旅程改用完整报告对象及精确公开帧断言，验证失败诊断可从受信metrics读取、未混入业务快照/结果，重新批准后只有新业务提交。

Python现有控制读取旅程连续读取两份独立JSON快照：两份完整报告、64字节错误码、全部整数取u64::MAX且布尔仍为false时含LF为3,417字节；后续普通错误及显式null报告为2,627字节。保持原4,096字节限制，前者尚余679字节；19项适用非网络工具测试通过。这里只验证有界表示和原值往返，不宣称运行期峰RSS、性能收益或低配资格。

当前源码、原始红绿、最终检查和产物摘要统一见`.cache/runtime-diagnostics/validation.json`，当前结果登记于[进度](../history/evidence.md#当前证据与未验证)。旧实现上的测试复现了问题。复核覆盖 Engine、actor 和工具流程。未运行真实网络、浏览器或负载，未重试此前被拒绝的执行；历史startup、64KiB并发期限及长尾问题仍未定位，M1与RF-01–RF-03出口继续开放。

## 可选扩展失败诊断

本节保留2026-11-03切片的历史验证范围；当前字段已升级为[运行期配对诊断](#运行期失败与宿主期限诊断)，旧字符串表示已删除。

2026-11-03 继续 M1 时确认，actor 原先丢弃扩展执行/提交的静态错误码，Engine 只保留失败总数；出队时的旧投递校验失败也直接跳过。该轮由 Engine 统一拥有失败计数与 `extension_last_error`，分别在出队校验、线程创建、执行/输出/提交终态更新，受信 metrics 可读。初始为 null；成功、正常无回复及控制启停不清空它，表示最近一次失败，并不表示当前服务未恢复。原有 `extension_failed` 仍包含取消或失效结果，该轮将失效的已排队投递纳入同一未成功终态计数；正常未启用/无许可的新输入和主动清队列不记伪故障。

生产只增加一个可选静态字符串和固定计数更新，不增加日志、错误列表、线程或依赖；码来自受信 Rust 分类，不输出插件异常文本、事件内容或凭据。actor 只为成功提交广播视图，扩展失败不回滚主应用已接受结果，不向浏览器伪造业务拒绝。创建失败码固定为 extension_spawn_failed；该分支已静态复核，未用真实线程资源耗尽验证，不能声称实测所有创建失败。

回归沿正常无回复→执行失败→坏输出→panic→非法动作→正常无回复/回复恢复→启停→后续失败进行，核对失败不改状态/修订、最近码保留及饱和后仍可更新。原撤权/重启旅程补保留码断言；新增真实 Host 同意换代使一个在途和一个排队旧投递失效的旅程，确认恰计两次且旧排队项未执行，新代次随后恢复。双客户端 actor 旅程验证受信 metrics 可见、失败/无回复不额外广播、成功回复仅新增一次提交、启停不擦除诊断，退出时队列 owner 回收。evaluator 夹具只控制结果与执行次序，本次未触发新的实际 worker 故障；既有真实 worker/网络回归由统一入口另行验证。

控制 reader 的完整路径还验证64字符诊断与全部u64计数饱和同时存在，含换行快照2,317字节，仍低于4,096字节上限；字符串不参与数值饱和转换。报告原有 engine_metrics_before/after 保留完整字段，阶段/队列计算仍只处理明确数值子对象，无旧字段兼容回退。

### 2026-11-03诊断切片验证

2026-11-03 该诊断切片源码的统一入口退出0：146项Rust、38项SDK、30项Python、格式/Clippy/类型/CLI及58份文档通过，日志 `.cache/extension-diagnostics-check-m1.log`；workspace锁定离线Release构建通过。真实双浏览器常规复核完成1,006条UI交互和负载160/160接受/内存提交/对端观察，拒绝、未知、未启动、重复、保护和满队均为0，p99为40.5ms，符合原100ms预算；采样峰RSS4,656KiB、平均单核CPU2.137%，故障后新操作恢复通过。前后管理快照均包含 `extension_last_error:null`，扩展首次成功回复及停止后主应用继续工作；故障码的确定性交错另由上述Rust旅程验证。

报告 `.cache/extension-diagnostics-event-standard.json` 的source SHA256为 `4b124935a9ff82b78f28c49fa5b557c8fd8c5e7babc61d1eac796de8eb2a7bc8`，事件程序为 `39b95f0c9073acd46296fdffc362e0e49155a7c6088e0b0cd762462b552a319b`，配套worker为 `05f87944a4678835c1844e12bb5536bd7c4b4e76e2b11cea0bee57f5d79f23a5`。只新增固定诊断字段与失败终态记录，没有调整执行/调度/资源预算；最终切片复核常规负载和空闲成本，前一生命周期切片的stress/soak结果在下节保留其原source与产物版本，本次没有把它们写成新源码已重跑。

最终空闲40样本/11.523秒，RSS首/末/峰均3,104KiB（约3.03MiB），CPU增量0.08秒、单核约0.694%，数字FD共8；服务和reader已回收，报告 `.cache/extension-diagnostics-idle.json` 与当前常规报告摘要一致。体积仍为空宿主1,774,992字节、事件程序2,088,848字节，合计3,863,840字节；空宿主产物与前轮相同。RSS/CPU短采样差异不能证明性能提升或回退，更不代替低配真机、能耗或长期稳定验收。

## 浏览器认证等待与恢复

2026-11-03 关闭 E-AUTH-01 已确认的永久等待缺口。页面每个认证请求独占 AbortController 和5秒计时器；超时取消原生 Fetch，等待请求终态再释放当前操作，所有终态清理计时器。登录期间显示退出入口，退出立即废止本页 socket/输入/草稿和 pending，取消并等待旧登录后再发送退出。未知退出保留再次退出/重新登录入口；旧回调不能恢复连接、清除新草稿或重放未确认输入。具体结果语义及浏览器调度边界见 [会话契约](../../contracts/host/event-sessions.md)。未新增框架、依赖、线程或周期轮询，计时器只在认证请求在途时存在。

Web25项回归覆盖正常登录/发送→登录卡住→主动取消或超时→迟到响应→显式恢复和新输入；退出卡住后分别验证再次退出、直接重新登录。还覆盖 Cookie 已应用但 continuation 未执行、重复操作、同步 Fetch 抛错、HTTP拒绝/网络故障、旧计时器不取消新请求和每条终态资源归零。夹具符合取消后的响应不再写 Cookie，但该逻辑夹具本身不能证明真实浏览器实现。

测试专用 `scripts/server_network_fixture.py` 将浏览器的 HTTPS/WSS 转发到真实 ServerProcess，上游正常验证临时CA和主机名，只在服务器已提交之后扣住认证响应头；该模块由原认证代理直接改名并扩展，未保留旧实现或别名。生产服务没有故障注入路由。认证故障旅程与常规负载分开记账；夹具拥有 listener、TLS socket、延迟响应等待和 handlers，关闭时释放等待、关闭连接并 join。以下认证报告及摘要属于改名前的已测版本，不将客户端取消写成服务器回滚。

### 当前认证切片验证

最终 `python3 -m scripts.checks.workspace` 退出0：146项Rust、41项SDK（含25项Web）、32项Python及格式/Clippy/类型/CLI/58份文档通过，日志 `.cache/auth-final-check-m1.log`；workspace锁定离线Release构建通过。新增两项代理回归使用实际TLS，从正常health开始，覆盖已提交响应扣留、已确认accept的未完成TLS owner、关闭回收、新代理恢复，以及隧道超时/协议错误必须可见。代理累计最多64个handler，所有handler共用5秒join期限，不静默忽略非关闭错误。

最终真实Zen 1.24b/Gecko159双profile运行退出0，报告 `.cache/auth-final-event-standard.json`。认证链包含登录实际5秒超时、主动取消在途登录、退出实际5秒超时；每次显式新登录后释放旧登录/退出响应，实际Cookie不被覆盖或清除，随后双端收发成功。另在原生Fetch已收登录头、页面continuation之前触发退出，精确核对两次HTTP状态均200、Cookie清空且无旧输入恢复。三条延迟回复均在上游已提交后扣留、实际尝试迟到写出并关闭owner；仅测试客户端取消后的Cookie边界，不模拟或声称服务端延迟提交被撤销。代理停止接入、关闭socket并join后才报告成功。

完整主流程1,006条UI消息与认证旅程5条分别记账；常规负载160/160全部启动、确认接受、内存提交并被对端观察，拒绝/未知/未启动/重复/保护/满队均为0，p99为37.5ms；服务器及可见worker采样峰RSS6,192KiB，平均单核CPU2.135%，符合原100ms/16,384KiB/10%预算。数据不含浏览器资源，不证明低配真机、能耗或正式业务容量；本次没有重跑stress/soak、独立空闲或未改动worker/组件六轮性能，不将已有版本报告改写为当前源码结果。

报告source SHA256为 `7ce061a67e73ceee253bfd3f870d1d161f66f4dd62db7b3ab9b490beb0f716d0`（含新增代理驱动），事件程序为 `16d5fd7cb75c945ac88b3fea68601630002b25c55eb3c3d4d44597af3a2b7c37`，配套worker仍为 `05f87944a4678835c1844e12bb5536bd7c4b4e76e2b11cea0bee57f5d79f23a5`；Release体积仍分别为2,088,848和1,774,992字节。仅替换既有页面认证等待，未增加生产依赖、线程或常驻资源；本机短测差异不作为性能提升结论。

首次完整浏览器验证在最后的已收头/退出交错超时，失败输出 `.cache/auth-event-standard.log` 保留；随后定向smoke `.cache/auth-fixture-smoke.log` 的静态诊断为ready、HTTP记录为空、接入保护增量0，定位到Marionette默认隔离域遮蔽了页面fetch，目标交错未触发。只将该单次测试包装放入页面执行域后，认证smoke及上述最终完整运行通过，未修改页面CSP、服务端期限/保护或浏览器证书验证。测试代理审查同时收窄关闭异常并补显式有界join；历史worker超时和事件129.5ms失败仍开放，未因本轮通过而关闭。

## 首状态与输入确认的有限等待

2026-11-03 实现 E-RESPONSE-01：登录后未收到首个合法状态，或已发送输入却未收到匹配结果时，页面按 [会话契约](../../contracts/host/event-sessions.md) 结束等待。当前 socket 与等待对象共同约束一个临时计时器；首个合法 snapshot/unavailable、匹配结果、断线、退出和视图失效均清理。pending 期间快照、requestFloor 以及错 ID 结果不能确认操作或延长期限；应用 unavailable 保留未知请求号，稍后可由新快照恢复。超时废止本页 socket/输入/草稿，显示未知结果和显式登录/退出入口，不自动重连、重放或撤销服务端操作。

Web 回归先在旧实现上得到24通过/7失败，记录 `.cache/connection-web-before.log`；实现后32/32通过，记录 `.cache/connection-web-after.log`，额外覆盖同步 WebSocket 构造失败。旅程从正常认证/已确认输入开始，覆盖首状态缺失、已提交但结果缺失、无关消息、旧回调撞新等待、unavailable/重启、关闭/error/协议/发送失败、退出及显式恢复，确认请求号与未知结果不被旧消息覆盖。当前 SDK 全部48/48通过，记录 `.cache/response-sdk-tests.log`；类型检查、Rust格式和Clippy all-targets `-D warnings`、JS语法及锁定离线workspace Release构建通过。

原认证代理直接替换为单一 `NetworkProxy`，支持扣留一个不超过16KiB的真实ServerProcess服务端文本帧，保持客户端→上游方向畅通并暂停上游读取，所有等待和handler有界。浏览器入口新增首snapshot与匹配result扣留→实际超时→显式重登→放行旧帧→新操作的旅程，故障消息单独记账；输入已提交的旅程要求对端先观察、重登快照精确一次，不能以新请求号重发未知操作。此入口与新增TLS回归当前尚未获得真实执行证据。

静态复核纠正三项测试取证问题：放行必须记录真实sendall尝试后的sent/peer_closed，不以done标志代替；代理关闭并join后再检查错误；上游EOF若有残帧明确失败。该等待切片驱动source SHA256为 `debb8febe45bf37e758cc367d511b9335f7a5809b35bf203398ad6333b0aed1d`，事件Release为 `bb2210b71fe2d22575121412d5e8e7a3e80ed1939a9fc3c8019d04da149ee7ce`、2,088,848字节；配套宿主仍为 `05f87944a4678835c1844e12bb5536bd7c4b4e76e2b11cea0bee57f5d79f23a5`、1,774,992字节。摘要仅标识该切片已检查源码和构建产物，不是浏览器或性能通过证据。

无网络Python定向回归18/18通过：5项实际tunnel帧流旅程覆盖拆分/合并、非法/超限/截断失败后恢复，以及暂停结果→客户端Close继续转发→实际sent/peer_closed放行→所有权清理→新流恢复；提前停机的done不能伪造发送结果。另12项既有发生器/报告回归通过，保留正常预算和错误终态门槛。日志分别为 `.cache/response-frame-tests.log`、`.cache/response-probe-tests.log`，不是Python全量或真实TLS通过声明。三个修改Python文件编译检查与58份Markdown检查通过，当前摘要及逐项验证状态保存在 `.cache/response-validation.json`。

实际TLS夹具测试在本轮沙箱内因本地端口绑定 `PermissionError: Operation not permitted` 失败；提权执行 `python3 -m unittest scripts/tests/test_server_network_fixture.py -v` 返回 `Rejected("rejected by user")`，未提供更多原因。未改用其他命令绕过该拒绝，当前未运行完整M1全检、真实浏览器及事件负载，不能声称该切片网络恢复或性能验收通过。前节认证报告、既有stress/soak和空闲报告保留各自版本身份；历史worker超时和事件129.5ms失败继续开放。

生产变更仅在受信页面，未增加协议版本、依赖、线程、常驻worker或空闲轮询；空闲页面不保留响应计时器。5秒是活动页面调度下的等待预算，不保证后台挂起页面准时唤醒，也不表示服务端收到操作被回滚或黑洞连接立即回收。正式连接监督、网络切换、持久ACK/幂等及真实低配设备仍无本轮资格。

## 扩展停机失败终态

2026-11-03 实现 E-SHUTDOWN-01，关闭正常停机时扩展join错误丢失的缺口。Engine原析构丢弃尚未轮询的扩展终态；现在正常路径显式清空排队、取消并take在途owner、join后返回静态失败，actor和主入口逐层展开返回值。正常worker_cancelled及晚成功不提交，其他未处理执行错误原样保留，线程panic归类extension_panicked。已被正常轮询记录的扩展失败仍只影响既有诊断，不追溯使之后的正常退出失败。具体行为只维护于 [事件契约](../../contracts/host/events.md)。

actor先设置停机、废止双端连接并释放输入/控制接收端，再等待扩展；等待期间不能向已结束的actor继续入队。析构复用同一个收尾函数作异常展开兜底，不再次panic；显式收尾take掉在途对象后，随后的析构不会重复join。主入口先完成network和actor两个join，再按既有network→actor→control优先级保留根因，不因前一个失败跳过其他owner回收。未增加线程、依赖、常驻字段、轮询、队列容量或新执行期限。

新增actor旅程从双客户端连接登记、两次实际接受及扩展在途/排队开始，用真实取消标志和门控确定停机时序，分别核对panic、script_execution、worker_cancelled及晚成功。另将第三条应用输入设为actor panic，再让在途扩展收到取消后也panic，确认原actor失败保留、没有二次panic终止或挂起。每种路径均核对先废止输入/连接、排队不执行、晚结果不提交、资源全部回收及新双端actor恢复；仅替换 evaluator 计算，本次未触发真实 worker 故障。管理入口旅程经过真实Unix控制输入的metrics往返，再quit/EOF，验证静态收尾错误及同时network失败的优先级，两owner均join后新实例恢复。

旧实现已在独立缓存workspace实际执行兼容旅程并退出101，结果显示panic及script_execution仍被旧actor按无错误返回；日志 `.cache/extension-shutdown-red.log`。该隔离运行没有覆盖工作树生产源码。修复后使用严格Result断言，actor4项和管理入口3项通过，日志 `.cache/shutdown-terminal-actor-green.log`、`.cache/extension-cleanup-app-tests.log`。本轮真实TLS提权重试仍返回rejected by user，未绕过拒绝运行网络测试、完整M1入口、浏览器或负载；上轮等待切片的真验证收和历史性能问题继续开放。

扩展停机切片当时执行 `CARGO_HOME="$PWD/.cache/cargo" cargo test --workspace --locked --offline -- --skip net::tests`：130项Rust通过，18项net::tests过滤，1项独立性能测试按设计忽略；不可简称全量Rust通过。SDK48项（含Web32）、无网络Python定向18项、格式/Clippy all-targets `-D warnings`、TS类型和58份Markdown检查通过，workspace锁定离线Release构建成功。各日志和逐项状态见 `.cache/extension-shutdown-validation.json`；该次未执行统一M1入口内的真实TLS/CLI生命周期Python及浏览器负载，不外推正式平台或完整停机资格。

扩展停机切片source SHA256为 `0091afc05d893ae627df6daa84a3c3c6ae55dbb2e7a5ddc3235b55921442fcfc`，事件Release为 `1e70f37185566c180988af20e1c195c9f38d28b62a821a3dbdc895dafb4b8db5`、2,088,720字节，配套宿主仍为 `05f87944a4678835c1844e12bb5536bd7c4b4e76e2b11cea0bee57f5d79f23a5`、1,774,992字节。该事件产物比等待切片小128字节，仅记录链接后体积，不据此推导性能收益；该次没有改执行器/VM/组件，未重复既有六轮性能或把旧报告换成新源码。后续worker诊断增量的摘要和限制见本文件开头引用。

## 业务流程与测试边界

页面回归共32项检查，包含两位参与者收发、认证失败/取消/超时和首状态/输入确认超时后的完整恢复旅程；真实组件 worker 覆盖跨调用恢复，事件引擎覆盖扩展取消/撤权。actor 与真实 WSS 的既有故障恢复另串成操作链，并验证观测没有执行或广播副作用。重点是操作与资源归属在多个状态变化后仍成立，计数不作为业务覆盖的替代指标。

| 流程 | 可观察结果 | 证据范围 |
| --- | --- | --- |
| 两位参与者未登录→登录→各自输入→双端消息和草稿→提交后丢失结果→显式重登→发送新消息 | 草稿保留；结果未知不自动重发；新快照只出现一次已提交消息；请求号续接；旧 socket 回调不能改新页面 | 页面逻辑、实际编译聊天插件及 SDK 校验；宿主快照/结果由夹具提供，不证明真实网络或授权 |
| 重复登录→一次确认发送→另一条在途时退出→退出期间再次登录/退出→确认退出→新登录继续发送 | 认证请求单次在途；本页权限先失效；Cookie 副作用按顺序结束；旧响应不能清掉新草稿或恢复旧输入 | 可控 fetch/WS 竞态，覆盖取消、超时、重复操作及失败恢复；真实 Cookie 另由 TLS 浏览器夹具验证 |
| 计数组件挂载→递增→计算完成后 VM 超时→同会话递增/重置→撤权/重授予→新会话继续 | 超时不改变完整 state/view/actions/revision；旧动作、旧会话及票据不复活；新会话状态独立 | 当前组件 JS、真实 worker、生产 100ms VM 期限及 Host 批准入口，无新增测试生产接口 |
| 双主体手工输入→扩展在途与排队→停启扩展/连接替换→晚结果→新操作 | 取消的代次不能提交或消费新实例的工作；旧连接失效；新连接续号并恢复当前扩展 | 引擎公开操作及受控 evaluator，只将取消与完成的交错确定化；实际进程和传输由其他用例验证 |
| 扩展在途与排队→撤销 read→晚结果→手工输入继续→尝试重启扩展 | 旧结果和排队不提交；聊天仍可继续；start 不重新授予权限 | 既有旅程只验证撤权和拒绝重启；当前受信逐项approve另有本轮恢复证据，Disabled仍须独立start，不自动重放旧事件 |
| 双客户端连接→正常输入→连接替换→迟到旧输入/断开→应用故障时排入新输入→恢复→连续 metrics→evaluator panic | 旧 owner 不消费新请求号或撤销新 owner；失败不提交状态；恢复广播给双方；metrics 不执行/广播；panic 退出通知网络、废止连接并回收队列及扩展 | 生产 actor、真实 Host 与有界队列，仅替换应用 evaluator；用通道确定在途交错，核对各阶段与等待计数，不在生产吞掉 panic |
| 真实 WSS 正常输入→逐条消费至消息速率保护→关闭回收→同会话新 WSS→新输入 | 限流与 actor 满队清楚区分，旧 owner 释放；新连接正常投递；固定限制和 TLS 验证开启 | 真实回环 TLS/WSS 与生产网络 owner，测试逐条取 Input 防止队列容量抢先触发 |

真实双浏览器入口另外验证 TLS、Cookie 标志、DOM 输入、交替消息、刷新/退出重登、可选扩展停止、应用停启、负载及故障后新操作；结果见下文。原始 JSON、边界和故障单测继续帮助定位失败，它们与业务操作链承担不同验证职责。当前全部为第一方合成验证，持久 ACK、真实成员/跨房间权限、离线同步及完整业务恢复尚未实现，也没有相应通过声明。

## 代码职责整理与契约对齐

runtime、事件引擎/网络层与 SDK 已按 [实现位置](../../architecture/overview.md#当前已创建的实现位置) 分开职责，生产实现与回归测试分文件。SDK 共用 JSON/文本/字段校验；整理时三个公开入口的运行时导出及 150 组原始样例的解析值、错误字段与整理前基线一致。本轮把 actor 从启动入口直接移出，旧实现不保留；队列、网络指标和纯数值 Timing 各自维护最小责任，报告校验、阶段组装、保护判定与预算判定分别处理。未新增常驻执行资源；本轮仅在 Unix 事件入口加入 nix 的安全 select/read 适配，既有授权、期限及队列容量继续生效。

既有修复继续回归：viewVersion/maxBytes 整数规范化后计预算及存储；扩展重复 start 拒绝并保留在途/排队；socket 每次读写复核连接撤销。输入前提已写入 Draft 契约：WSS **version:2** 增加 inputRevision，全部调用方同批迁移，旧封套拒绝；view1 保持全局修订精确匹配，view2 由应用显式选择独立追加，列表更新保持 token，声明变化/撤回/重启轮换。token 不是权限，最终提交复核及失败保态保持。Web 完整验证视图预算、Unicode、字段和修订单调性，结果不代替快照；列表更新保留输入 DOM 和草稿，无自动重发。锁定离线 Release 构建通过；当前 worker/组件 standard 与非预期超时复核见性能记录，原生泄露工具本轮未重跑。

本轮全面审查将当前视图的只读访问改为受授权借用，提交时直接转移其所有权，删除零消费者的 Commit.view；测试包装及无连接 guard 的入口仅编入测试。页面只有一个当前认证操作，独占5秒计时器与取消控制器；退出立即废止本地 socket/输入，取消并等待旧登录 Fetch 终态后再发送退出，保留 Cookie 副作用顺序；同步发送失败同样废止连接并保留未知状态。Browser/ServerProcess/证书 fixture 的失败路径保证关闭其资源。具体修复、跨层职责和所有权映射统一见 [审查记录](local-host.md#代码审查与资源所有权)；本次没有新增依赖、协议版本或业务能力。

进一步删除 actor 快照和应用输入构造临时 JSON 时的深拷贝，并删除 executor 编码前的源码/输入副本及正文到帧的复制；只在同步编码中借用，跨队列仍转移自有字符串。连接登记通过析构统一废止，actor 退出守卫与网络 owner 错误负责通知停接入，内部故障不会伪装成用户凭据错误。`QueueMetrics`、`RateLimit`、主体索引、请求号和工具操作已按 [命名规范](../engineering.md#清晰且统一的命名) 同步实现、测试和文档；未保留旧内部别名，WSS v2 字段及校验保持。

Marionette 工具问题（cookie 结果形状、profile/进程收尾、CA 扩展、导航突发触及连接速率保护）均通过修测试驱动处理，没有放宽服务端防线。脚本正常收尾、关闭临时浏览器/服务器并清理 profile/证书后才输出报告；不据此声称所有异常终止均无遗留。

## 浏览器负载实测

以下三轮属于后台收尾切片，保留该版本的源码与产物摘要；后续诊断与当前认证切片的常规复核分别列于上节。

本轮修复后台退出与管理输入后，于2026-11-02在 Apple M1 Pro、8逻辑核、16GiB、macOS ARM64、Rust 1.87、两个真实 Zen 1.24b/Gecko 159 临时 profile 中串行运行最终 workspace Release，standard/stress/soak 三轮均退出0。源码、驱动与产物摘要已核对；证书验证全程开启，结果只适用于本机第一方合成验证。

常规完成1,000条交替 UI 消息及6条草稿/纯文本/刷新/退出重登交互，共1,006条用户消息均被对端观察；过载和持续各有26条前置 UI 消息。各轮均验证隔离会话、Cookie 标志、草稿编辑/改回、可选扩展停止后聊天继续、应用停启、shell health 和负载后显式新操作恢复；未受信 CA、错误主机名及过期证书均拒绝。浏览器及临时 profile/证书收尾后才输出报告。

| 负载 | 计划 / 实际启动 | 发送端确认接受 | 宿主提交 / 对端观察 | 明确拒绝 | 未知 / 未启动 | 计划发送→观察 p99 | 判定 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 常规 | 160 / 160 | 160 | 160 / 160 | 0 | 0 / 0 | 38.5ms | 通过正常预算 |
| 过载 | 1280 / 201 | 144 | 149 / 149 | 0 | 57 / 1079 | 393.562ms | 通过保护/恢复检查 |
| 持续 | 960 / 960 | 960 | 960 / 960 | 0 | 0 / 0 | 38.5ms | 通过正常预算 |

各轮 stale_revision、已提交但对端未观察、重复、协议错误、发生器失败、遥测错误及无法解释的引擎/连接失败均为0。正常轮保护与满队增量为0；过载 p99 仅来自149个观察样本，未知与未启动完整计为容量损失，不套正常轮预算。

过载57次未知中，5次已提交并被对端观察，仍不能称为发送端确认。实际完整输入 received=198、成功入 actor=192、消息限流=6；actor 取出192，其中旧 owner 丢弃37、实际 dispatch155，后者分为接受149与真实 session_closed 拒绝6。connection_failed 也增加6，与消息限流次数相等；其余保护、入队失败和数据写失败均为0。发生器启动201次不等于网络收到201条，未到达也保留在unknown中；排空后的聚合不能强行关联某个未知 ID。

发送侧每计划秒实际启动68/33/33/33/34，5/5次有限重连成功，上限7；未知不换号重发，每秒仍有施压。未持续达到计划256/s，未测得应用吞吐饱和点；本轮只证明实际输入保护、完整记账、全部接受观察与新操作恢复符合预期。

| 队列（测量后进程寿命峰值） | 常规 | 过载 | 持续 |
| --- | --- | --- | --- |
| actor 总/单队峰值，容量32 | 1 / 1 | 9 / 9 | 1 / 1 |
| outbound 总/单队峰值，单连接容量8 | 4 / 3 | 9 / 6 | 4 / 3 |
| actor/outbound 测量前后深度 | 均0 | 均0 | 均0 |
| actor/outbound 满队负载增量 | 均0 | 均0 | 均0 |

队列 count/total 取窗口差值，峰值保持寿命语义；Receiver 释放的帧计 discarded，不作为零等待样本。下表为已完成操作的窗口均值，单位微秒；应用执行嵌套于 dispatch，不能相加。排队样本还包括连接命令/出站帧，不是同一请求的分段尾延迟。

| 窗口均值（μs） | 常规 | 过载 | 持续 |
| --- | --- | --- | --- |
| actor 排队 | 18.413 | 18676.739 | 30.228 |
| 应用 evaluator | 6565.344 | 5954.774 | 6409.779 |
| dispatch | 6650.181 | 6009.665 | 6490.611 |
| 广播构造/入队 | 6.7 | 5.611 | 6.566 |
| 出站排队 | 17142.006 | 6104.894 | 17382.86 |
| 数据帧 send | 40.746 | 13.643 | 34.684 |

正常负载窗口没有新增握手，TLS handshake 均值为 null；stress 的有限重连产生5个握手样本。完整 before/after/count/total/max 保存在报告；这些聚合没有逐请求相关性，不能仅凭均值定位长尾或宣称优化收益。

| 服务器与可见 worker 资源 | 常规 | 过载 | 持续 |
| --- | --- | --- | --- |
| 250ms 采样峰 RSS（KiB） | 7472 | 7376 | 7664 |
| 负载＋排空累计 CPU（s） | 0.26 | 0.16 | 1.37 |
| 负载＋排空墙钟（s） | 12.163 | 7.588 | 62.17 |
| 平均单核 CPU（%） | 2.138 | 2.109 | 2.204 |
| 服务准备至ready（s，含凭据准备） | 0.798 | 0.011 | 0.011 |

正常轮 p99、RSS 与平均 CPU 均满足既定参考预算。资源不含两个测试浏览器，RSS 可能重复计算共享页并漏短命 worker，启动不是 OS 冷缓存，CPU 不是能耗或唤醒次数；不声明低配真机或长期稳定验收。独立空闲采样及 worker/组件的既有基线见 [性能记录](performance.md)。

报告为 `.cache/shutdown-event-standard.json`、`.cache/shutdown-event-stress.json`、`.cache/shutdown-event-soak.json`；三轮源码/driver SHA256 均为 `2cc962f9d7ec0a99bd447ab74e222e983e441dd40438b957ac863a8b3a50e491`，事件程序为 `354d09d098bf393a0427258b262b4d7c8e886f84abf2eaea4b05d40e11d1663e`，worker 为 `05f87944a4678835c1844e12bb5536bd7c4b4e76e2b11cea0bee57f5d79f23a5`。报告保留有限合成样本，不含临时凭据或真实业务内容，缓存不提交。

历史失败仍开放：`.cache/stage-event-standard.json` 与 `stage-event-standard-failed-budget.json` 的160/160全部接受/提交/观察，但 p99 **129.5ms** 超过100ms，严格退出1；同条件一次复核 `stage-event-standard-repeat.json` 为38.5ms，未复现。前轮 `re-audit-event-standard.json` 为58.5ms。本轮38.5ms不能证明已找到或修复原长尾，不放宽预算、不反复复跑直到通过；原 worker 偶发超时同样未定位。

后台收尾切片 workspace Release 体积：空宿主1,774,992字节，独立事件程序2,088,848字节，配套合计3,863,840字节。相同构建配置下事件程序比前轮增加32字节；此数值包含整次改动与链接裁剪，不能单独解释为依赖库固定体积。空宿主二进制 SHA256 与前轮完全相同，网络/Unix输入依赖仍只位于独立包；本轮没有重跑未改动的 worker/组件六轮性能。该次构建只在本地验证，远端 CI 与部署未经验证。

## 当前限制

仅审阅过的第一方合成包，事件服务器及获准插件可读正文，**仅 TLS 传输加密，未实现 E2EE**。无真实账号、密钥恢复、业务持久化/持久 ACK、离线同步、原生客户端或完整 OS 权限沙箱。普通退出/EOF 收尾与资源故障测试不能推导所有进程崩溃、机器故障或全部平台均可靠。

后台 actor/network 致命退出现在可唤醒保持打开或只有半行的 Unix stdin，主入口保留真实错误并 join；本机故障证据见 [生命周期收尾](#后台退出与管理输入收尾)，不据此声明无人值守 daemon 或所有平台/机器故障均可恢复。应用处理仍串行，长业务由连接/事件及宿主持有状态，JS 只处理短事件；实测后再决定优化，当前不据经验引入池化。

认证等待已增加活动页面5秒取消预算，具体恢复证据见上文；取消不撤销服务器已收到的操作，也不保证不同请求/标签的服务端提交全序。迟到服务端登录仍可能替换同主体会话，连接失效显示未知并由用户显式恢复；本轮没有引入服务端代次协议或正式身份系统。输入法组合提交尚缺真实浏览器流程证据，未认定发生误发送。

## 登录正文边界与会话契约评审

2026-11-05，推进RF-03现有会话实现收口。旧body仅拒绝head.raw中已预读的多余字节，随后read_exact只取Content-Length；头先消费后才到达的合法登录JSON加尾随字节，以及头/完整正文恰好占满2048B预读、rustls仍留尾随字节，都能走入登录并替换旧会话。旧的`{}trailing`样例自身缺少凭据，不能用它的400证明尾随检查。

本轮将TLS握手/指标/头读取与唯一私有route分开，机械比对原Host校验至路由末尾保持完全相同；不加入测试hook或第二条登录路径。body在原read_exact后借rustls Reader的into_first_chunk检查已解密缓存：非空返回http_trailing_data并在JSON/认证/会话副作用前400，无Cookie；空或WouldBlock继续，其他错误沿http_body_failed。没有新缓存、额外分配、socket读取、EOF等待或预算放宽；不承诺检测未解密/未来TLS记录，也未单独测量该借用检查的耗时。普通GET和注销仍各自只保证原head预读边界，WSS后续交库处理。

三条真实TLS旅程位于net/tests/login_tests.rs，复用已有验证证书、hostname及TLS1.3的客户端和会话表。专用回环连接在read_head后通过通道屏障才发送完整有效credential JSON加x，不靠sleep碰分段；另一旅程直接观测2048B head.raw和rustls剩余1B。两主体先正常登录、WS收发，再收集畸形登录响应/旧会话期限/关闭标志，先释放全部旧连接再断言；拒绝后原Cookie双方继续、正确重登/旧Cookie401/新Cookie恢复。截断仍为传输错误且无HTTP拒绝，完整合法正文无需EOF。该私有 route 测试不计入 Net 接入与握手次数，现有全Net验证独立保持。

沙盒首跑因OpenSSL证书前置失败，未取得产品红测；获准的沙盒外旧代码执行中两项明确失败：status400=false、Cookie存在、目标close=true/另一主体false，旧主体映射失效，确认实际会话替换；第三截断/完整正文旅程通过。修复后同一三项测试源码全部通过，完整红绿和源码身份见`.cache/login-framing/login-red.json`、`login-green.json`及red快照。错误断言只输出布尔/主体，不输出响应、令牌或Cookie。

受限契约逐条复核覆盖：启动/配置预检和启动配置所有权；摘要/凭据校验与900秒会话；Cookie/固定路由/Host/Origin；同锁重登、注销和两类管理撤销；WSS主体与Lease按连接编号清理；actor/Engine最终close复核；明文字节/消息/队列/期限预算；listener和连接线程停机/join；页面单一认证操作、Fetch取消、结果未知与显式恢复。三处措辞已按实现收窄：固定503属于HTTP登录/注销，WS锁故障保持连接错误；32条消息预算由Text/Ping/Pong共享，Close独立有界结束；GET只检查head预读后缀。未把这些文字修正写成实现新能力。

正文边界及 TLS 测试已复核。会话契约在此范围内转为 Reviewed。事件、内存聊天、正式身份、存储和隔离契约仍待评审。Reviewed不等于独立审计、平台资格、性能或RF-01/02/03整体完成。完整集成、Release与重新申请的真实双Web结果统一在[进度](../progress.md)本轮条目登记，旧审批拒绝和旧失败保留原身份。

## 本轮持续负载与执行阶段关联

2026-11-05，实际执行当前Release事件服务、原未改worker和双独立Zen1.24b。证书校验开启，错误CA/hostname/过期证书均拒绝；认证、连接、两主体会话管理和权限恢复完成，最终正常停机。60秒16/s，计划/启动/接受/内存提交/对端观察各960，未知/拒绝/未启动/重复/协议错误/接受未观察及保护/满队增量零。p50/p95/p99/max为8.5/13.5/19.5/107ms，250ms采样峰RSS7808KiB、平均单核CPU2.171%；资源只含服务与可见worker。唯一失败为max>100ms，严格退出1、未超时，负载后新操作为null、未执行；不因其他恢复通过而补算该项。

本轮首次取得真实浏览器与执行阶段的精确关联：observed从75增至1035，三槽保留的subject1/request613、196、396均为负载内新请求，不把前置初始化或另一主体同号当对应样本。最慢sequence573/request613计划晚发23ms、发送→peer84ms、发送→result85ms；其executor79.784ms，spawn起止差4.306ms、请求写完→首响应72.128ms、完整响应→EOF3.255ms。8次idle累计68.866ms是宿主墙钟等待，包含睡眠/调度与worker尚未回应时间，不等于CPU、VM执行或可直接消除的开销；这些重叠观测不能相加为全链路剖面。

另一request396的spawn占44.716ms，说明当前长区间不止一类；无逐请求worker内部阶段或OS调度跟踪，尚不能认定worker、调度、等待机制或加解密根因。actor/出站排队及广播统计仍为聚合，不能用均值代替这条请求的排队时间。该107ms为当前真实未达标项，历史未复现项另行暂挂跳过，保留原结果和门槛，也不据单轮新旧数值声明优化收益。原始报告、命令、源码与二进制身份见`.cache/login-framing/browser-soak.log`、`browser-soak.json`、`browser-soak-report.json`及`validation.json`。

## 聊天完整容量与事件契约评审

2026-11-05，针对RF-03仍为Draft的事件/聊天内存实现逐条核对，发现单条512 UTF-8字节、保留16条的组合没有纳入JSON转义成本。实际聊天包原样在state和view保存正文；引号或反斜线逐字节转义后，合法第12条即超过原12KiB view，尚未满足16条承诺。只增加view还会遇到原16KiB state、32KiB AppOutput和16KiB出站/页面限制，可能从提交前拒绝变成提交后断开，因此必须沿完整通路核对。

先用现有聊天JS和旧SDK取得invalid_event_view红测；再用原Release、实际worker和双独立验证证书的Zen页面取得真实红测：第12次容量请求、512字节正文被拒绝，累计accepted12/rejected1包含前置一条正常操作，不误计为12条容量成功。两次红测的源码和旧产物均冻结；无正文/凭据出现在失败诊断。无网络Node测量另核对最大安全编号及最长96字节来源，16条最坏state/view/完整输出分别18,558/18,698/38,393字节，来源长度测量不表示新增包已准入。

生产在crate私有limits统一state20KiB、view20KiB、AppOutput44KiB、服务端完整出站24KiB；Rust Engine/WS、TS SDK、受信Web、负载探针与受信测试代理同步。20KiB state＋20KiB view＋2KiB payload及封套组合不超过43,110字节；worker64KiB及执行器1MiB仍足够。入站16KiB、单条512字节、16项、消息/明文字节速率、队列、worker/写期限及授权/提交顺序保持。出站8槽×最多8个owner的纯序列化payload长度上界从1MiB变为1.5MiB；不把该理论长度当分配或RSS上限，不声明零成本。

新Release真实双Web常规验证中，同一容量旅程19条512字节合法消息成功，前16条转义正文完整保留、后续混合UTF-8正确滚动；512字节空白由实际worker拒绝一次，双页历史及发送端草稿保持，新合法请求恢复。SDK使用同一真实聊天JS旅程；Rust验证view归一化20,480/20,481、state20,480/20,481、payload2,048/2,049、原始输出45,056/45,057及拒绝保态/耗号/恢复。页面和探针用合法JSON达到完整24,576字节再超一，避免以非法JSON冒充长度检查；失效旧回调不能恢复输入，新连接可继续。代理验证完整大快照的分头/分包/合包、控制/结果顺序、超限拒绝和新流恢复。各层旅程范围分别记账，不将Node夹具写成真实网络或将合成Rust输出写成实际JS。

事件评审覆盖Engine操作与最终授权、输入新鲜度、唯一修订/事件号、应用提交、扩展票据/排队/取消及唯一join；actor的连接代次/出站/停机，受信控制查询和页面单连接/未知/显式恢复。三处描述按实现收窄：初始化及depth1 invoke的输出events校验但不投递；管理实际执行后清队/发布取消，原InFlight直到poll/shutdown才join；停机检查在管理/poll前及邮箱返回后，不保证并发原子准入或OS硬期限。聊天明确固定两主体共享房间、无动态成员ACL，宿主提供身份与字节准入，应用负责领域追加/空白与16条滚动。事件和聊天内存契约据此转受限Reviewed；正式身份/供钥/持久授权/隔离及M1整体仍开放。

复核覆盖生产限额、Engine、浏览器和代理探针、actor，以及 SDK、Web 与 Rust 的共享边界。均属同任务协作，不是独立安全审计。243文件基线、全部命令/原始报告/红绿源码和最终汇总见`.cache/event-contract-review/validation.json`；常规/过载/持续的当前测量及检查结果只在[进度](../progress.md)登记，不改写历史报告或以容量修复宣称长尾根因已解决。
