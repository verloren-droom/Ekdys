# M1 收尾核对

核对日期：2026-11-05。**M1已完成本机第一方参考范围的有限验收。** 本轮真实独立恢复及最终完整M1检查均已通过，受影响契约与RF-03出口已核对。依据为[原M1退出条件](../roadmap.md#路线与依赖图)及[RF-01–RF-03](../roadmap.md#m1参考基线)，没有放宽检查或增加产品实现门槛。技术决定见[ADR-0014](../../decisions/0014-m1-reference-combination.md)，状态索引见[进度](../progress.md)。

验收限定本机macOS服务端、两个独立Web上下文、精确准入的受信第一方包、IPv4回环HTTPS/WSS，以及独立Host×SQLCipher和恢复参考工具。保留项不阻塞本次限定范围的收尾。相应能力采用前的安全门槛继续有效。本轮不启动M2实现，也不授予产品持久化、不可信执行、平台正式支持或发布资格。

## 出口逐项核对

| M1要求 | 验收结论 | 范围及后续门槛 |
| --- | --- | --- |
| 参考部署、设备及资源方案 | 本机macOS服务端＋双Web的系统/架构、设备、启动管理、资产与测量边界已记录，见[参考边界](reference-boundary.md)及[资源方案](performance.md) | 当前设备是取证参考，最低支持配置、其他机器及安装客户端另验 |
| 威胁模型、信任及可见性 | 受信操作者/OS、包准入、Host开始/最终授权、TLS终止及秘密落点明确；独立恢复的外部root/目标/epoch信任前提已冻结 | 不声称E2EE、同用户攻击隔离、持久授权新鲜度或防回滚资格 |
| RF-01/02选择与最小组合 | Host→worker→提交、双Web、内存保护、包准入、Host×SQLCipher、独立恢复和现代App Sandbox独立native机制已有实证 | Keychain成功供钥列为待验；生产JS worker未集成OS文件/网络隔离 |
| F-01/F-02参考决策 | [有限选择矩阵](reference-boundary.md#当前参考组合的有限选择)已明确交付/执行、离线、更新、可见性、当前授权和恢复输入 | 不关闭全部目标否决条件；安装端及未来可下载模块另评估 |
| 关键契约Reviewed | 九份受限契约已评审，本轮[存储契约](../../contracts/host/encrypted-storage.md)纳入独立恢复接口，见[索引](../../contracts/README.md) | 原生供钥仍Draft；正式身份、产品恢复和隔离须冻结适用契约 |
| 构建、功能及故障恢复 | 本轮真实SQLCipher18组旅程及原完整M1计划通过，命令、源码/产物和清理终态可复核 | 未执行的平台/故障不借局部结果补资格 |
| 资源与尾延迟 | 相同生产源码/Release的已有standard/soak通过原25/100ms及资源预算，有限样本p99均14.5ms | 本轮未重跑浏览器或负载；不外推冷启动、低配、长期稳定性或商业SLA |
| RF-03整体出口 | 参考接口、秘密/连接/进程所有权、错误顺序、授权/数据寿命及证据身份核对完成，无阻断当前范围问题 | 同任务协作复核，不是独立安全审计；保留项继续可见 |

## 本轮独立恢复与最终检查

本轮从`.cache/m1-closeout-ready/final.json`接续259份零漂移基线，精确副本见`.cache/m1-recovery-closeout/before/`，执行前计划见同目录`METHOD.md`。非文档变更仅为独立工具manifest、lock、main、新私有`recovery.rs`和唯一Python存储控制器。生产host、ekdys-server、worker、KeyOwner及根workspace依赖未变，不将合成数据库或恢复接口接入业务路径。

独立工具新增`seal-recovery`和`recover`。恢复根与数据钥独立随机生成；68B封套使用既有精确ring版本的AES-256-GCM，AAD绑定固定domain/plugin及数据库之外的预期目标/非零epoch。每个根只用于一次封装尝试，失败同样销毁，该跨进程约束由受信控制owner负责。恢复输入没有原数据钥字段，完整认证成功后才打开既有数据库，复用唯一Host授权/事务旅程。错误静态可见，恢复过程无明文存储、旧格式或钥回退。

| 本轮实际检查 | 结果与证据 |
| --- | --- |
| 独立工具严格Clippy | locked/offline、all-targets、`-D warnings`通过，6.189秒；`.cache/m1-recovery-closeout/clippy-initial{.json,.log}` |
| 独立工具最终格式 | 通过，0.462秒；同目录`fmt-check-final{.json,.log}` |
| 真实SQLCipher原生旅程 | 18组全部通过，6.181秒；同目录`storage-initial{.json,.log}`，含正确dev包清理和重建，无旧binary复用 |
| 独立恢复 | 实际覆盖并清空原DEK后，两次新进程从同一封套恢复既有库，复用fresh Host默认拒绝、新批准、最终复核、事务/版本及生命周期检查 |
| 恢复负向与收尾 | 35项拒绝通过，含错根/目标/epoch、输入缺短/尾随、损坏/交换封套、不覆盖已有封套、链接/FIFO/过宽权限、缺库不创建；受控原库/封套保持，临时文件已清理 |
| 最终完整原M1计划 | `python3 -B -m scripts.checks.workspace`退出0，77.999秒；同目录`m1-final{.json,.log}`，无超时/中断/遗留后代 |
| Rust workspace | 265项功能＋1项doc通过；5项原忽略、0过滤，含20项真实回环TLS/网络测试 |
| SDK/Web及Python | 类型检查及56项SDK/Web通过；96项Python工具测试通过，ResourceWarning按错误处理 |
| 静态、构建与CLI | fmt、严格all-targets Clippy、debug构建、空宿主及四种CLI探针通过 |
| 文档 | 完整计划当时74份Markdown通过；最终整理后另执行同目录`docs-final{.json,.log}`，结果汇总于`validation.json` |

实测SQLCipher4.20.0 community、CommonCrypto、SQLite3.54.1；工具SHA-256为`fc9b92ebb26a06d71cd351eccd3a2463ba517c7ccb557b9f3a19a0d769cfe693`，控制器为`e695ae314d75a11263e59f2c54b1d397a72984f927758f38bfa9eb5f525c37da`。恢复不改写封套、不恢复旧批准。两次新进程都执行原完整授权旅程，其中首个fresh Host有真实新写，旅程末尾另一个fresh Host只重批读、写仍拒绝，没有把数据库重开代替新授权。

独立工具新增ring0.17.14/nix0.31.3精确依赖，子锁新增21包，全部版本/校验值与根锁已有条目一致，原22包未更换；自有版本仍0.1.0。官方注册表、维护者仓库、支持政策、公告和精确包API核实见同目录`official/analysis.json`。ring只承诺最新发行支持，没有LTS承诺；公开公告未列项目不等于无漏洞证明。首次受限DNS及默认Cargo缓存缺包导致的离线锁失败保留，随后官方授权读取和正确仓库缓存成功，不改写初次结果。

## 当前生产Release的有限验收

本轮逐份核对生产源码和两个Release摘要，与`.cache/m1-closeout-ready/validation.json`相同。host为`5699dd33878609d6794a78a45c0f3a3d8c78dbce733aa45ab075c75f1dff9210`；ekdys-server为`6de1f93e2fc55a213c8334de7ce36b9e8128575ddf8e9652888a4ff2bf452af4`。沿用该产物已取得的浏览器资格，本轮未无改动重跑负载，不宣称新测量。

此前按预定方法运行一次原standard，通过才运行一次原soak。Zen1.24b两个独立临时profile仅连接正常验证证书的IPv4回环HTTPS/WSS，不改系统信任。两次先完成20条功能消息及认证/连接/会话/权限故障恢复，再施加两主体、扇出二、扩展停止、16/s的原负载。没有并发构建、预热、删除首项/慢样本、放宽预算或用重跑结果覆盖首次失败。

| 原门槛与测量 | standard | soak |
| --- | --- | --- |
| 计划/启动/接受/对端观察 | 各160 | 各960 |
| 丢失、重复、未知、未启动、接受未观察、协议错误 | 均0 | 均0 |
| 计划发送→对端p50 / p99 / max | 10 / 14.5 / 15.5ms | 10 / 14.5 / 32.5ms |
| 服务端及可见worker采样峰值RSS | 6048KiB | 8368KiB |
| 单核平均CPU | 1.892% | 2.428% |
| 原25/100ms、16384KiB、10%门槛 | 通过 | 通过 |
| 用户p99<20ms目标，本次有限样本 | 达到 | 达到 |
| 负载后新操作/正常停机/无遗留后代 | 均通过 | 均通过 |

命令、报告、stdout/stderr与身份见`.cache/m1-closeout-ready/{standard,soak}{.json,-report.json,.stdout,.stderr}`。分位仍用排序后`floor((n−1)×fraction)`；RSS为250ms采样服务端及可见worker之和，可能漏短命worker，不含浏览器/控制器。最慢项32.5ms完整计入；有限通过不是吞吐饱和点、冷启动或最低配置资格。

## RF-03接口、所有权与信任复核

复核覆盖独立 Rust 模块、Python 业务流程、验收条件及最终源码身份。记录见`.cache/m1-recovery-closeout/rust-review.json`和最终`validation.json`；这是同任务协作，不是独立安全审计。

| 交界 | 结论 |
| --- | --- |
| 批准与最终提交 | Host独占权限/代次，安装与持钥不授予能力；恢复不保存票据/会话/批准，旧候选不随重批复活，原begin/final及COMMIT前复核保持 |
| 根、目标与epoch | 外部受信owner独立提供，根只用于一次seal尝试；输入/文件/格式/AEAD拒绝先于开库，AAD绑定不等于epoch新鲜或同epoch防回滚 |
| 秘密与文件 | Rust helper自有root/DEK及解密缓冲由Zeroizing持有；控制器清空原DEK后仅留不可逆扫描身份；封套exclusive0600及同一regular/private句柄，不输出原始私钥，不声称清除密码库/OS全部副本 |
| 事务与进程 | 唯一Store独占连接/候选/事务，回滚或unknown/退役保持；恢复复用原授权旅程；原Child独占进程组、双管道/EOF与直接child回收，无第二清理路径 |
| 隔离 | 独立现代App Sandbox最小机制已实证；主动继承FD仍是能力，生产JS worker未集成OS隔离，不能开放不可信代码 |
| 证据身份 | 生产模块源码/Release未变；新工具重建后运行，native、控制器、源码、锁与日志分别绑定；全检后仅Markdown整理，最终差异/身份见冻结汇总 |

## 收尾基线Release的真实常规验收

此处仅保留历史结果及原引用，不是当前生产验收。早前收尾基线的160条均正确到达，丢失/重复/未知/协议错误0，计划发送→对端p50/p99/max为9/30.5/40.5ms，RSS7920KiB、单核CPU1.889%；p99超过原25ms，整体退出1，负载后新操作未执行。正常停机、证书负向及负载前恢复通过，不能据此声称该轮负载后恢复通过。

原命令/完整报告/原stdout为`.cache/m1-closeout/browser-standard.json`、`browser-standard-report.json`及`browser-standard.log`。后续同产物诊断、不同候选及当前生产通过分别保持身份；分位算法、首项/慢样本和失败门槛未追溯修改，当前有限资格见上文。

## 保留项与后续进入条件

本批未配置 Apple 开发者签名及配置描述文件，也未复验 Keychain 成功供钥组合；历史未复现startup、64KiB并发、退出后长尾及未采用候选首项失败按原身份保留、暂挂跳过。有新复现或归因时再处理，不能用当前通过声称历史根因修复。旧浏览器30.5ms超25ms基线、无效夹具及未采用候选继续保留于原缓存；调查集中见[执行记录](worker.md)和[性能记录](performance.md)，不再作为本轮待办重复执行。

M2正式业务持久化前仍须落实恢复根保管、外部epoch/当前授权新鲜度、持久身份/批准撤销、轮换备份及产品恢复；本轮不检测同epoch数据库回滚，不覆盖任意崩溃/断电、部分写入/sync故障或父目录耐久。M3完成实际目标文件/网络/进程隔离及不可信开放证据；M4具体实现时评估UI/安装端。Linux/NAS、其他机器、低配及最低版本另验。无损压缩/有界解压当时仅列入M2–M3后续规划，当前归M2-2交付单元；已有内存切片与剩余适配见[进度](../progress.md)。

下一轮可按路线图进入M2平台无关核心；依赖保留能力的实现仍等待相应安全门槛，不提前编写业务插件。
