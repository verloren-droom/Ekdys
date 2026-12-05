# M2：受控多记录加密存储

日期：2026-11-10。当前`ekdys-storage`提供受信Rust调用的多记录、版本和逻辑配额，已有完整加密副本、逐条对账及源终态交接；引用／根已绑定受保护启动快照，支持独立恢复、显式目标选择和固定启动入口发布。SDK／认证WSS的[插件选择记录调用](#插件选择的数据调用增量)与[独立持久事件发布／查询](#持久事件发布与查询增量)已有本机回归，契约已完成本轮受限Reviewed；已有[固定修订的记录范围读取](#固定修订的记录范围读取)，已有[有界分段上传](#有界分段上传)，当前接入[产品记录编码](compression.md#产品数据库的记录编码)，其实际验证以[进度台账](../progress.md)为准。普通读写位置准入、进程退出恢复、复制／对账及公开请求寿命已有各自证据；文件增长拒绝后的原owner清理与新Host恢复已有完整回归；当前受保护供钥接入[提供方响应](startup-credentials.md#外部提供方管道交接)，冷解锁仍固定原选择且必须重新批准。单文件加密备份及未轮转／两次轮转历史新目录重建、移除原目录／正常根后的真实恢复、备用Recovery接收验证均已有本机证据；本轮原副本资源旅程也完成actor复制、两条WSS排队、三库144条恢复及CAS核对。真实独立根保管与当前选择权威、已泄露根及全局旧副本处置仍待目标验收；正常来源丢失后的既有恢复接口不重复列为待实现。普通应用state／view恢复、持久投递、无界流及独立后台任务接口尚未交付；当前原混合standard／soak及压力恢复已按本批 p99 25 ms、最大值 100 ms 的门槛通过，本机参考范围有限收尾；历史初始化偶发继续观察且不阻断，复现即排查修复。新优化及实际边界见[收尾核对](closeout.md#通用读取与io固定成本优化)，不将本机结果外推为全平台或历史根因已永久修复。取舍见[ADR-0023](../../decisions/0023-product-storage.md)。

## 行为与模块边界

`Context`固定外部预期的非零16B存储ID、plugin、namespace及`Limits`，不从待打开数据库学习期待。namespace及记录ID是至多64字节的机器标识，不是主体凭据或业务ACL；受信路由负责选择它们，插件不能取得数据库路径、裸SQL、连接或数据钥。`StorageRead`／`StorageWrite`仍是独立的plugin self能力，不继承内存记录权限，也不因解锁成功自动批准。

创建和打开分别调用，不保留缺失库自动新建、补表、换钥或重置分支。创建先取得写票据，锁定目录后在私有文件预留前复核，原生准备后再次复核，schema／context事务提交前最终复核；预留准入后自然到期不能追溯删除文件，后续失败可能留下需显式处置的空或不完整私有库。COMMIT或目录同步不明返回`storage_initialization_unknown`，不把它当作可安全重复创建。打开严格核对格式、精确schema、外部context及实际记录／配额，再配置写入模式，不初始化错误数据库。

每记录原始正文最多65,536字节，持久BLOB统一为10B头及RAW／LZ4 payload、最多65,546B；共享codec负责有界格式，原SQLCipher负责认证加密，不增加第二层MemoryKey。调用方显式指定最多4,096条记录、最多64MiB正文的逻辑配额，不能将它们称作物理数据库／WAL硬配额。`begin_write`的`None`只允许新记录，`Some(revision)`只允许匹配版本的更新；每记录版本从1递增，内部全局修订与记录数／正文总量在同一事务更新。打开时单次有界核对实际记录与计数，写入按增量更新，不逐次扫描全表。

一个Store独占一个目录lease和原生连接，读写候选独占借用Store，无排队、后台线程或自动重试。读候选仅在最终版本／授权复核后交付，缺失结果同样复核；写候选在COMMIT前最终复核，拒绝显式ROLLBACK。复用已核对的自动回滚状态规则，清理失败和提交未知分别可见；放弃写候选保守退役连接。新Host／撤权／停用／同ID重装不能复活旧候选，库中不保存可恢复的grant或票据。

| 模块 | 唯一职责与所有权 |
| --- | --- |
| `model.rs` | 严格Context／Limits与记录输入边界；Record正文不实现Debug／Clone |
| `location.rs` | 私有目录／目标与sidecar检查、单活lease、显式新文件预留及目录同步；lease持续到Store销毁，成功close后仍保留；维护点沿原私有FD检查读取WAL长度 |
| `keys.rs` | 随机DEK生成、固定88B认证封套、外部hash／Context／epoch核对与消费式DataKey；不负责文件／保管／授权 |
| `engine.rs` | 仅内部数据钥优先配置SQLCipher、验证内核／保护配置、限制SQLite单行分配；数据库校验与写模式准备分阶段 |
| `store.rs` | 精确schema／context、唯一连接／当前计数、事务及候选的开始和最终授权、Ready／Locked／Retired、回滚／未知／退役 |
| `store/events.rs` | EventKey固定精确包／主体／key的保留地址；专用读取及create-only写入复用原连接、授权、事务及配额，普通记录入口不能访问内部事件行 |
| `store/range.rs` | 同一SELECT以类型／长度守卫取得修订及一次有界完整编码BLOB，当前row内借用；RAW由Rust只复制请求slice，LZ4沿原单次全块有界还原后取片，逻辑长度与最终授权复用原PendingRead，不保存跨消息游标或明文缓存 |
| `store/candidate.rs` | 复制与交接共用的双票据及借用停止观察器／源故障分类／目标清理，避免重复错误和资源owner |
| `store/handoff.rs` | 已有目标双快照逐条完整对账、显式取消、最终双票据及源终态关闭，不选择current |
| `tests/handoff.rs` | 正确维护交接、等计数正文分叉、撤权／取消／失败保态、新Host重新批准 |
| `store/copy.rs` | 单一完整复制事务、双向授权、短源快照、逐条有界正文、目标提交／取消／清理；不切换当前源 |
| `tests/copy.rs` | 多记录／多修订复制、新Host重批、取消／撤权／目标故障后源恢复及真实加密磁盘检查 |
| `tests/records.rs` | 合成真实数据库旅程，包含双能力、多个记录、边界值、撤权及密钥封套／文件拒绝后的恢复 |
| `store/tests/file_failure.rs` | 私有六阶段子进程入口，沿原Store验证实际COMMIT拒绝、原限制下清理及新Host恢复，不向生产暴露故障开关 |
| `scripts/ekdys_tools/storage_file_failure.py` | 复用原Child独占子进程监督；只限制故障child，核对回执、父配置保态、私有文件及失败目标身份 |

状态与资源所有权按上述模块维护，服务／actor只负责受信组装，不复制底层存储或私有文件规则；每批的实际协作与验证范围按对应证据登记，同任务交叉复核不是独立安全审计。

## 原生依赖与显式验证

默认features为空；`sqlcipher`显式启用可选rusqlite／nix／zeroize／ring及本地ekdys-protection，实际适配限Unix。通用core不依赖该存储库，JS不持有原生存储接口；服务端宿主仅通过显式可选sqlcipher feature组装该适配，普通默认构建不链接数据库。选择feature本身不能证明所链接库有加密：运行期还须取得SQLCipher身份、受支持内核及HMAC／零明文头／内存保护等配置，否则拒绝；无明文回退。当前固定官方macOS原生库可沿[准备与收据入口](../updates.md#构建与发布文件)构建，历史手工构建仍见[官方原生记录](../m1/storage.md#官方来源与复现)；Linux及其他目标自动准备另验，不把CommonCrypto限定复制成产品后端接口。

新检查入口显式接收安装前缀，不从源码路径或固定机器位置猜测：

```sh
python3 -B -m scripts.checks.product_storage --sqlcipher-prefix SQLCIPHER_PREFIX
```

它复用原`storage_environment`选择固定Rust工具链、原生库／头文件及局部pkg-config环境，以独立`target/product-storage`运行锁定离线的feature-enabled严格all-target Clippy、私有封套／真实事务故障测试、记录测试及匿名管道跨进程供钥旅程；输出保留命令、源码／原生构建文件及测试产物摘要。普通`check_m1.py`仍运行原完整计划和默认feature图，二者结果分别登记；不能用默认feature通过代替原生能力验证。

独立`tools/storage-check`仍验证此前固定合成格式、WAL／进程崩溃、真实事务故障和销毁原DEK后的独立恢复。新适配负责产品通用多记录／namespace／配额边界；本批没有复制其合成标记、固定plugin或恢复封套为产品格式，也不能将原工具的崩溃／失钥恢复资格自动归到新适配。当前两个有效格式的职责分别说明，后续接入若替代同一能力，应删除被替代实现，不保留兼容双轨。

## 官方维护来源与许可证

2026-11-06从[Zetetic Community入口](https://www.zetetic.net/sqlcipher/community/)核对SQLCipher上游归属，再查询[SQLCipher官方最新发行](https://api.github.com/repos/sqlcipher/sqlcipher/releases/latest)和[rusqlite官方最新发行](https://api.github.com/repos/rusqlite/rusqlite/releases/latest)：分别为稳定非预发布`v4.20.0`（2026-10-27）和`v0.41.1`（2026-10-28）。本批使用原已核验SQLCipher4.20.0／SQLite3.54.1原生构建，以及锁定rusqlite0.41.1／libsqlite3-sys0.39.1，不新增较旧维护线。具体设计／API仍以[SQLCipher设计](https://www.zetetic.net/sqlcipher/design/)及[API](https://www.zetetic.net/sqlcipher/sqlcipher-api/)为依据，原始状态／摘要见`.cache/m2-product-storage/official-results.json`和此前`.cache/storage-native/official.json`。

同日官方[SQLCipher公开安全公告](https://api.github.com/repos/sqlcipher/sqlcipher/security-advisories)与[rusqlite公开安全公告](https://api.github.com/repos/rusqlite/rusqlite/security-advisories)均返回空列表；这只是本次公开查询结果，不是无漏洞证明或完整供应链审计。后续升级仍须核对官方发行／公告、实际链接内核、保护配置及真实授权／恢复旅程，不能靠缓存固定版本长期跳过维护。未把当前稳定版称作官方承诺的LTS。

SQLCipher为BSD-3-Clause，rusqlite／libsqlite3-sys及nix为MIT，zeroize为Apache-2.0 OR MIT；ring复用已锁定0.17.14，现为显式feature的实际密码依赖，沿原Apache-2.0 AND ISC。SQLCipher归属及许可条款见[官方LICENSE](https://github.com/sqlcipher/sqlcipher/blob/v4.20.0/LICENSE.md)，Rust包许可证按已校验发布包清单核对。原生库、SQLCipher及依赖的分发须保留相应许可声明；当前实现不代表已完成产品打包／分发审查。

## 连接锁与资源设计

本批以Ready／Locked／Retired替换原usable布尔，新增显式lock／unlock，不保留备用连接、钥槽、池或自动重试。lock成功同步释放SQLCipher持钥连接及缓存，但保留目录lease和原context／用量期待；反复冷解锁要求重新提供钥、重读认证密文，复用首次open同一schema／context／实际记录验证，且不接受锁期间不同Usage。原COMMIT未知／回滚失败／Drop退役不能被lock→unlock复活。

Host整体锁是授权owner，Store锁是连接owner；组合控制方应先锁Host清除grant，再取消或消费候选、锁Store，失败不补偿放开Host。整体锁定的Host不能open／unlock；解Host锁后可冷准备但无启用／grant，实际业务仍须重新批准。单独Store锁不清Host有效grant。本批Engine已接整体锁，运行期供钥见下节；外部根／最新期待保管仍未闭合；受保护字节接口不代替根保管。

原生close失败现由私有Failure保留Connection给已有Store，明确Retired并继续保有lease；普通错钥拒绝且候选确认close后仍Locked。构造失败没有已发布owner，返回静态错误后析构终态兜底，不声称其关闭已确认。目录重开前同时复核原FD和当前父目录身份，避免只验证旧准备时路径；无每笔新增目录IO／后台线程／常驻FD。

针对大量插件的内存问题，本批只读核对当前真实装配：

| 资源 | 当前约束与所有者 |
| --- | --- |
| 已安装插件 | Host最多128项，仅声明／状态／grant，安装不创建worker或VM；每manifest最多8权限 |
| 当前事件执行 | 1主应用＋至多1扩展；主actor串行，扩展至多1inflight，当前装配至多2临时worker；每调用新VM，完成／取消／超时回收 |
| 排队与连接 | actor输入32、控制8、扩展等待8；连接线程最多8，每轮及退出join回收；每主体至多1活跃WS，当前仅2主体 |
| worker预算 | VM堆8MiB／栈256KiB／协作100ms，父调用期限1s；OS NOFILE32／CPU2s／CORE0／FSIZE0；不是RSS或进程树上限 |
| WS缓冲 | 出站8项／每项24KiB，入站frame／message16KiB，write buffer64KiB；有限容量不等于没有占用 |

源码依据：`crates/ekdys-core/src/{host,manifest}.rs`；`apps/ekdys-server/src/engine.rs`、`engine/extension.rs`、`app.rs`、`net.rs`、`net/{threads,websocket}.rs`；`crates/ekdys-executor/src/unix.rs`、`crates/ekdys-runtime-quickjs/src/vm.rs`（当前路径）和`apps/ekdys-worker/src/invocation/limits.rs`。未发现每插件常驻VM或无界队列的现实现；本轮不据此增加池化框架。公共executor本身没有全局执行配额，未来多应用必须先在可信宿主装配加入统一并发／内存预算，不得把128安装槽视为128并发保证。当前没有父服务RSS／FD／进程树总硬上限，本批源码审查不能替代大量插件／低配实测。

## 受保护随机数据钥与供钥边界

`Store::create/open/unlock`统一消费`DataKey`，不再接收公共裸32B数组。`DataKey`字段私有，无raw构造／读取、Clone、Debug或序列化接口；即使句柄已解封，Store仍复核完整Context绑定，再进入原生适配，不能挪给另一库／路由。已被替代的公开裸钥入口直接删除；引擎只在模块内借内部数据钥配置SQLCipher。

`SealedKey::generate`接收独立32B高熵解锁根、Context及非零u64密钥封套epoch，在内部随机生成32B DEK和32B salt，仅返回88B密文；生成过程的暂存DEK不向调用方交付。调用方须先可靠保管封套和独立hash／context／epoch，再创建数据库。`SealedKey::open`先核对精确长度／header和外部预期SHA-256，再认证解封为消费式句柄。错误根／epoch／Context、封套替换或损坏均明确拒绝，无默认钥／重置／明文回退。

格式为8B `EKDYSKEY`＋32B salt＋32B加密DEK＋16B tag。HKDF-SHA256从外部根与随机salt派生独立子钥，info及ChaCha20-Poly1305 AAD绑定用途域、规范Context摘要和epoch；AAD另绑定header与salt。每新salt派生新子钥，固定全零nonce只用于该子钥一次。Context摘要绑定独立storeID、长度前缀plugin／namespace及两个逻辑配额，避免字段拼接歧义。正文／root／派生暂存由自有Zeroizing容器持有；不据此保证依赖内部、OS缓存或所有内存副本已擦除。

SealedKey生产API只处理内存中的封套字节，不读写钥文件、不选择最新期待、不保存根、不授予Host许可。测试控制器以私有临时密文文件及匿名管道演示跨进程保管，但不是产品提供方。封套可以反复解封，DataKey不因外部hash／epoch变动而自动失效，控制owner必须管理供钥时序与当前期待；epoch不是数据库revision、数据钥轮换或独立防回滚证明；若根／hash／context／epoch全套同时回退，本模块没有外部新鲜度权威。独立高熵根与其他用途分离仍由可信控制owner保证，类型和HKDF不能证明调用方未重复使用其他根。

## 原Engine装配与精确权限

事件服务的默认feature仍为空，只有显式`sqlcipher`＋Unix才提供`Engine::create_storage/open_storage/read_storage/write_storage/unlock_storage/copy_storage/close_storage`。Engine继续独占原Host，最多一个长期附着源Store；未附着返回storage_unavailable，重复附着storage_attached，Context不属于原应用storage_wrong_application，完全没有存储声明则permission_undeclared，均在开库前拒绝。只接受消费式DataKey，Engine不保管root、封套文件或另一份授权表。

应用必须保留AppHandle；额外StorageRead／StorageWrite只允许optional/self，未启用feature或必需存储声明明确拒绝。启动Approved只对应AppHandle及扩展原有事件能力，不自动授予存储；CLI启动也只申请应用处理权限，避免拒绝可选存储导致整个应用无法启动。受信Rust或管理端随后逐项明确批准。`approve app`只选AppHandle；`approve/revoke storage read/write`分别路由同一应用的精确能力，不能被当成扩展读／写。

持久控制的application从单一key改为精确声明列表，仍由原PermissionKey绑定包hash／scope／purpose／required。Deny先原actor撤权后准备并提交，Allow先候选／独立新期待确认／提交后才同actor授予；保存Allow不恢复启动grant。非AppHandle存储决定不主动清空state／view、不取消扩展或广播，但原Host的plugin generation仍使旧票据失效；只允许新工作继续。

整体lock按Host锁定→取消投递／清空应用→Store.lock执行；连接关闭失败显式返回，Host保持锁定，不补偿解锁。unlock authorization只解Host锁；库仍须显式重新供钥冷解锁，并分别重新批准／启用。正常actor退出无论扩展清理是否失败都尝试显式关闭Store；扩展错误优先，其次报告存储错误，Drop只作终态兜底。单独stop app不等于整体连接锁。

受信Rust直接存储读写借同一个Host完成开始及最终授权，复用源连接；复制临时另持目标连接及页缓存。直接API不新增排队／线程／VM／池或常驻root，不改变内存事件revision／requestFloor／view／metrics，也不发布消息。下述公开data／event通路共用主体requestFloor并保留适用执行／拒绝观测；各入口不能混写其计数语义。记录COMMIT不把memory_accepted变成持久事件ACK，独立event日志也不改变普通apply行为。当前没有原始HTTP数据库接口、普通事件自动持久化或正式业务插件；运行期控制owner接线见下节，独立根／当前期待的持久保管继续推进。

## 插件选择的数据调用增量

2026-11-08增量已完成 **Reviewed（本机受限范围）**；公开记录链路已有本机定向及同源默认／SQLCipher完整回归，精确结果和限制见[进度E-PUBLIC-DATA-01](../history/evidence.md#当前证据与未验证)。本轮增量评审范围和限制见存储契约，不扩大平台资格。协议格式、字段预算、授权顺序及未知语义只维护于[插件选择的公开数据调用](../../contracts/host/storage.md#插件选择的公开数据调用)。

`engine/data.rs`复用原Engine的已认证主体、公开视图声明、应用执行闭包和唯一Store。客户端仅提交声明action／有界文本；同一已准入应用返回严格StorageAction，Rust在AppHandle及Store各自的开始／最终授权后交付读取或提交CAS写入。Context、路径、DataKey和供钥仍由原受信owner选择；StorageRead／Write保持plugin:self，按主体选记录是应用路由规则，不声称新增通用业务ACL。actor将data_result定向发送给请求连接，不提交应用state／view、变更公共修订或投递扩展。

零第三方运行时依赖SDK的`./data`子入口提供请求构造及StorageAction／DataResult严格解析，`./record-download`组合固定修订的范围读取，不提供SQL、钥、路径或重试入口。`storage-js`参考包声明`record`动作：处理器只以受信source选择记录，公开输入描述普通read、带expected的write或read_range元数据，不能指定另一主体记录；更新产物须经完整内容审查并显式迁移精确允许名单。正常事件入口仅用于初始化，不以事件内存接受冒充持久记录提交。

数据调用与普通input共用当前进程的请求号上界，但不提供重启后幂等性。只有成功COMMIT返回committed；提交未知保持精确unknown，断线未获完整回执同样要求调用方显式读回及CAS对账，不自动重放。默认构建返回storage_unsupported，原生仍限Unix/sqlcipher，不新增HTTP路由、线程、连接池、自动压缩或自动供钥。该公开记录调用的SDK、原Engine及实际原生／WSS旅程已分别通过并由已登记完整回归覆盖；这些结果不代替下节新增持久事件代码的证据。

## 固定修订的记录范围读取

2026-11-08新增实现已完成 **Reviewed（本机受限范围）**，范围和评审依据见存储契约；协议、字段预算和失败语义只维护于[固定修订的分段读取](../../contracts/host/storage.md#固定修订的分段读取)。实际功能、静态检查、完整回归及测试内观测以[进度](../progress.md)登记为准，本轮定向及完整回归已经实际通过。

`ReadRange`约束每片至多8KiB、记录至多64KiB；`Store::begin_read_range`用同一SELECT先以类型／10–65,546字节真实长度守卫取得修订和一次有界完整编码BLOB，在当前row内借用并严格校验头；RAW由Rust只复制请求slice，LZ4沿原单次全块有界还原后截取当前片，totalBytes始终是原始正文长度。`PendingReadRange`复用原PendingRead的最终授权、位置和修订检查，不增加跨消息SQL事务、游标、快照缓存或连接。SQLCipher原页认证／解密工作仍计入成本，一次BLOB物化不表示一次物理读取或页解密，也不能按Rust片长宣称数据库只读取同样字节；本次机制与验证状态见[范围读取的有界编码物化](closeout.md#范围读取的有界编码物化)。

原`engine/data.rs`将准入应用返回的read_range声明交给同一Store，再把片段编码为规范带填充base64；二进制正文不经过JS处理器。原AppHandle、StorageRead及公开请求寿命仍逐片执行，普通read继续限2KiB UTF-8文本。SDK的`downloadRecord`绑定同一主体／socket，顺序最多八片，固定首片记录修订并完整核对后才交付结果；取消或失败清理自身缓冲，传输资源仍归调用方。下载本身不增加服务器父任务、跨段原子授权或自动重试；上传按下节独立候选与父期限处理。

真实WSS旅程在可信Rust启动准备中预置64KiB二进制与重复文本，沿原actor、准入storage-js实际worker及SQLCipher读取，覆盖主体分离、缺失／空值、片间CAS更新、撤权／整体锁和重新供钥批准后的恢复。测试内只记录八片下载的数值耗时与实际回执字节，既有网络、队列和期限预算保持；这些有限开发构建观测不构成Release、低配或长期资格，最终执行结果见进度。

本增量只在server的`sqlcipher` feature显式复用锁文件已有的`data-encoding = 2.11.1`，许可证MIT；没有新增第三方crate或更改锁定版本，默认构建不启用该可选功能。2026-11-08由缓存manifest的repository核对[维护者仓库](https://github.com/ia0/data-encoding)，再从Rust官方[crates.io索引](https://raw.githubusercontent.com/rust-lang/crates.io-index/master/da/ta/data-encoding)确认最高稳定版2.11.1且未撤回；官方main的2.12.0-git不是稳定发行。官方公开安全公告返回空列表仅是当次查询结果，不证明无漏洞或完成审计；没有公布LTS承诺，后续升级／发布须重新核查。403、504及超时尝试与最终结果均保留于`.cache/m2-record-ranges/official/`，没有借编码接入降低加密、授权或协议保护。

base64是传输编码，不是压缩。产品SQLCipher已复用同一codec，网络没有压缩协议；可信Rust在确定记录数据边界后才选择IfSmaller，实际消费者成本与适用范围见[产品编码记录](compression.md#产品数据库的记录编码)。

## 有界分段上传

2026-11-08新增实现已完成 **Reviewed（本机受限范围）**，协议及结果状态只维护于[上传契约](../../contracts/host/storage.md#有界暂存与一次提交的分段上传)。实际验证和限制见[进度](../progress.md)，只覆盖契约明确的增量范围，不把分段传输称为压缩或无界流。

`engine/upload.rs`独占严格封套、原票据和两槽候选，Engine原主体请求号上界仍是唯一权威；已有连接代次绑定候选，不新增ID分配器。每槽正文一次分配且最多64KiB，4KiB片经有界临时解码缓冲写入原候选的当前范围，不因每片增长而重分配。原actor在连接替换／释放及循环中清理，Engine存储锁／冷解锁／关闭／交接入口在尝试前失效所有候选，同Context重新附着不能复活旧上传。

准入应用只在begin和完整末片选择record／CAS期待／总长，首末必须精确相同；逐片复核原AppHandle与StorageWrite票据和输入声明。原一秒begin期限不刷新，最后一片才借用唯一Store创建事务，沿原显式cancel／最终授权／COMMIT结束。没有跨消息SQL事务、文件暂存、第二连接或新增线程，部分片不改变数据库／用量；提交未知保留原错误，丢末回执须显式读取对账。

SDK顺序上传并严格核对每次完整回执，输入只快照一次以防调用方跨await修改，完成或失败清理自身快照；不自动重试／cancel。这里的本机缓冲释放不等于擦除JS、TLS、数据库引擎或已交付的全部副本。产品数据库按[共用codec](compression.md#产品数据库的记录编码)接入可信Rust逐写策略，公开上传明确Disabled；读取仍透明还原已压缩记录，配额与备份保持原始正文及精确编码语义。

## 持久事件发布与查询增量

2026-11-08本轮增量契约已完成 **Reviewed（本机受限范围）**；独立事件日志功能已完成本机定向与同源默认／SQLCipher完整回归，见[进度E-EVENT-PUBLICATION-01](../history/evidence.md#当前证据与未验证)。同一进程中新owner与真实独立进程恢复分别取证；本轮事件专属提交屏障／SIGKILL及新进程原key对账已通过，详见下节。真实小记录Release负载与大数据混合并发仍分别登记，不宣称M2-2整体验收。唯一请求、处理器输入／输出、回执、授权及未知语义维护于[持久事件发布与查询](../../contracts/host/storage.md#持久事件发布与查询)，本节只描述模块与交付边界。

本轮在原SQLCipher库内增加独立的只追加事件日志：专用EventKey以精确包摘要、受信主体及调用方独立保留的key派生内部地址，普通记录操作不能触及；原Store专用API只创建或读取，复用同一位置检查、加密事务、最终授权和条数／字节配额。正文再次核对身份及原action／value摘要，复制、备份及完整交接均包含这些行；容量耗尽拒绝新发布，不删除去重历史或增加旁路缓存。

原Engine的publish先按当前AppHandle／StorageRead查已有项。同key同输入直接确认原提交，不再次执行处理器；异输入拒绝publication_conflict。仅明确缺失才检查当前公开声明并运行不含state的发布输入，将处理器纯事件声明经严格校验、AppHandle／StorageWrite最终复核及原COMMIT提交。lookup无需旧view token，仍须当前调用和存储读授权。actor只把event_result交原请求连接，不调用普通apply、不改state／view／公共修订、不触发扩展或广播，不创建持久投递owner。

本批补齐的是独立日志提交与查询能力，不交付业务插件、任务执行或普通应用状态恢复。断回执必须显式以原key、原输入和新的请求号确认，或者lookup对账，不自动重试；同库重开仍须新Host及批准。换包、换主体、复制后双库或旧快照回退不构成同一全局去重权威，也不承诺全局exactly-once。默认构建仍不链接数据库，原生能力仍限Unix/sqlcipher；没有新线程、连接池或自动供钥；事件写入明确Disabled，读取统一校验已认证的持久编码。新增4项Store、3项Engine、1项实际双WSS链路及8项SDK场景已通过本轮验证；原生全计划的4个SIGKILL点仍属于原Store记录／复制边界；本轮另加2个事件Store屏障和1个Engine交付前屏障，各自保留实际故障范围，不扩大平台资格。

跨语言边界复核发现合法数值数组的计量差异：300个0.000001经原Rust解析及紧凑编码后为1,501B，JavaScript再次stringify则为2,701B。SDK的found回执校验已改为复用原重复字段扫描定位根payload的原始片段，并继续执行同一严格JSON／数值／Unicode／深度校验及2,048B上限；本地parsePublishedEvent仍按JS编码作预检，Rust独立核对最终输出。针对数值数组、转义根键／正文、多层嵌套同名字段、引号括号、重复键／坏语法及精确／超界原始字节的新增测试通过；实际Rust提交并查询300个小数的1501B紧凑payload也通过。修复后的定向和同源默认／原生完整计划均通过，修复前完整回归只保留中间证据身份。

### 事件提交屏障与独立进程恢复

2026-11-08在原私有测试进程owner中补齐事件专属故障证据，不增加生产故障开关、公开连接或运行期线程。Store两个独立进程分别停在真实事件INSERT与逻辑Usage更新完成而COMMIT未执行、以及原COMMIT已成功返回的位置；父进程观察精确监督屏障后SIGKILL并回收，再以新Host／Store供钥和明确新批准恢复。检查原key正文、候选存在或缺失、记录／全局修订、逻辑字节数及实际SQL行数原子一致。未提交分支确认缺失后显式提交一次；已提交分支重复create拒绝且不增加Usage。四条记录数量配额满时新key拒绝，已有普通记录CAS仍可恢复；64KiB是typed Store边界，公开Engine事件的4KiB记录／2KiB payload预算保持。

Engine另由独立子进程执行原publish，原COMMIT返回后将业务回执仅留在本进程内存，stdout只发不含正文／钥／event_result的监督屏障；父进程SIGKILL后以全新Host／Engine及新批准重开。原key／原输入确认duplicate而不重执行selector，异输入冲突；主体与精确包摘要各自隔离，新key发布及再次冷重开核对通过。该旅程沿既有确定性测试evaluator，不称真实worker／WSS回执丢失、COMMIT内部I/O故障或断电。实际worker和WSS另由原网络旅程及下节负载验证。

定向18.556秒通过原4个记录／复制SIGKILL点、新2个事件Store点和新1个Engine点，并复验原WSS发布。原生完整计划继续原8阶段／240秒内部预算／11份产物，实际结果只在[进度E-EVENT-RECOVERY-LOAD-01](../history/evidence.md#当前证据与未验证)登记；全部源码、监督回执和二进制身份封存在`.cache/m2-event-restart/`。

### 完整保护的数据通路负载

2026-11-08新增3项显式ignored负载，复用原网络Fixture、DataServer／DataClient、actor、准入JS和真实Release worker，实际链路为证书验证TLS1.3／IPv4回环WSS→原Host双重授权→原SQLCipher页认证加解密／FULL提交→私有匹配回执。没有调整原速率、队列、字节、操作期限或存储预算，依赖和自有0.1.0保持。两个主体使用各自正文，每次CAS实际改变修订和内容，读回同时精确核对两者。

| 负载 | 固定到达计划与实际记账 | 从计划时间到匹配回执的合并p99／max |
| --- | --- | --- |
| 常规10秒，合计16次/秒 | 160计划／160尝试／160成功；未知、拒绝、未启动均0 | 19.295／20.243ms |
| 极限5秒，合计256次/秒，只读 | 1,280计划／330尝试／254成功／76未知／950未启动；原速率边界关闭10次连接，客户端没有收到逐请求拒绝 | 59.480／63.371ms；只描述成功回执，不适用正常负载20ms目标 |
| 持续60秒，合计16次/秒 | 960计划／960尝试／960成功；未知、拒绝、未启动均0 | 19.245／55.691ms |

延迟采用nearest-rank，保留发生器迟到，不只计服务端执行时间；正常两组要求全部成功，p99不通过剔除失败改善。常规／持续发生器无超过10ms迟到，最大1.150／1.806ms；极限1次超过10ms、最大10.583ms保留。压力下未知只记录不重放，新连接只执行随后计划的只读操作；actor／outbound满队及非预期业务错误均零。常规／持续合并p99低于20ms不等于每个请求20ms以内、各主体单独p99承诺、生产SLA或长期／低配资格。

三组均在负载前分别通过可信IfSmaller的64KiB重复记录和不可压缩RAW记录的八段WSS下载及完整还原，单次完整下载约42.6–45.9ms；它们不在小记录计时窗口内，也不代表压缩／上传／事件混合并发已验收。公开新写仍Disabled，已认证压缩记录仍自动有界解压。

外层250ms采样的进程树RSS峰值常规／极限／持续为13,184／15,808／15,744KiB；测试进程同时包含Rust客户端、服务端、TLS与SQLCipher，可见worker另计，短worker可能漏采且共享页可能重复，不是独立部署服务端占用。OS累计user／system CPU分别0.731／1.518s、0.724／1.151s、3.792／8.024s，包含已等待的采样命令；各被测测试约12.328／6.772／61.800秒，构建不在该资源窗口内，不套用旧独立服务端CPU预算。

WAL轮询观测高水位分别852,872／193,672／1,058,872B；不把轮询称精确峰值。即使性能断言失败也先执行负载后新读对账、撤权／新批准／CAS和显式关闭，再由同一进程中新Engine重新供钥／逐项批准、读回两个主体的实际正文／修订。三组均正常回收，最终WAL／SHM为0；新owner恢复约82–85ms包含该恢复旅程，不混为单次读延迟。独立进程恢复另见事件与既有启动／存储证据。

逐次原始延迟、发生器各秒尝试、完整metrics、资源采样、恢复和失败信息保留在`.cache/m2-event-restart/data-profile-attempts/`。使用原固定工具链及SQLCipher环境构建Release测试后，显式执行`net::tests::data_tests::load_tests::authenticated_wss_protected_data_standard_load`／`_stress_load`／`_soak_load`，传原`EKDYS_STORAGE_TEST_WORKER`和`--ignored --exact --nocapture --test-threads=1`；原默认及native完整计划不因这些可选性能测试被替换或裁剪。

## 公开请求寿命与取消增量

2026-11-08增量已完成 **Reviewed（本机受限范围）**，现有`input`／`data`／`event`／`upload`共用的定义只维护于[公开请求寿命与取消](../../contracts/host/events.md#公开请求寿命与取消)。网络owner在入队前建立一秒绝对期限，原actor借用原连接关闭／会话到期、shutdown和该期限，主调用以栈上观察器交原执行器；排队与计算不刷新期限，不增加任务注册表、共享取消owner或常驻worker。`engine/request.rs`合并三处应用执行与诊断，原Host、Store和执行器继续分别承担授权、事务及子进程回收。

实际SQLCipher旅程验证处理器忽略停止后返回合法记录／事件声明仍不能提交，原密文文件及已提交正文／修订保持，新的合法请求恢复。实际双WSS旅程在worker成功spawn后的传输检查点撤销原会话，核对取消及直接子进程清理、旧Lease释放、重登后记录／事件缺失及新CAS／发布恢复；不称QuickJS当时正在执行CPU计算。原最终授权、候选显式cancel及清理错误保持；成功COMMIT或提交未知不被随后取消改写。

新增9条Rust旅程、定向与同源默认／原生完整回归以及原执行器三类负载的实际结果见[进度E-REQUEST-LIFECYCLE-01](../history/evidence.md#当前证据与未验证)。这些证据只关闭当前公开请求寿命的本机功能范围，不交付独立后台任务接口，不把执行器合成负载当作WSS＋SQLCipher端到端性能、低配或长期资格。有界上传／下载与适用产品压缩按各自记录推进；事件专属进程故障及真实小记录负载已有本轮证据；更长流式边界、大数据混合并发及最终恢复／资源范围审核继续按原退出要求完成。

## 运行期控制owner与命名整理

实际服务仅在显式Unix/sqlcipher下接受最先的`--storage REFERENCE HASH`，与原手工／受保护启动凭据来源组合。原管理员proof通过及包准入后，StorageReference先外部hash再严格私有4096B JSON，固定原应用Context／epoch／88B封套及可迁移DB路径。两个存储目录与配置／检查点／可选授权状态／启动凭据实际分离；引用目录lease＋一个DB观察FD归控制owner，DBlease仍归Store。

运行期`create storage`／`open storage`／`unlock storage`先成功flush提示，再经原ControlInput读取精确32字节root；同次write可包含命令、二进制root及后续命令。预读／行暂存Zeroizing，消费原槽清零；owner退出优先，终止监督先清缓冲再join。root认证后仅DataKey经原有界actor邮箱移交，不增加root常驻、线程、池或每记录I/O。错root正常静态拒绝；短帧／非FIFO／输入或输出故障结束原控制流，入队回复未知不重发。create显式创建新目标，open／unlock只打开既有目标，Host锁／存储锁／重新批准与start各自独立，具体协议见[存储契约](../../contracts/host/storage.md#服务运行期的受控供钥)。

此前固定视图版storage-js仅验证基础存储装配和真实QuickJS初始化，其旧产物摘要及结果保留原身份；当前源码已改为上述受控记录动作参考，不能借旧通过结果宣称新调用已经验收，也不保留固定视图旧实现。默认构建不链接数据库，也不执行该feature集成模块。此前原生checker已从Cargo JSON取得并核对真实host worker／服务／lib-bin-startup测试等10份产物（含copy与handoff测试），真实执行feature集成测试并收集当时源身份，修正之前只Clippy编译集成测试的证据范围缺口；该计数不作为本轮新增产物或通过状态。

中文描述按用途改为启动凭据／密钥封套／配置文件／校验值；自有启动模块、类型、CLI及静态错误统一startup_credentials／StartupCredentials，删除原命名入口，无旧格式或命令别名。加密用途域同步为精确`Ekdys encrypted startup credentials`＋NUL／初始格式字节，旧格式的封套不会被当前实现接纳；当前源码须重新生成并验收。历史.cache路径及证据标识保持原身份，不回写旧通过结论。

## 向新位置创建完整加密副本

本批把DEK轮换与备份共用的完整快照复制落实在原适配中。源必须同时具备读写许可，目标DataKey绑定原Context；目标目录独立，目标数据库只新建。目标schema、Context、全部记录与原每记录／全局revision和逻辑计数在一次事务提交；源仅持短读快照，之后继续独占借用到commit／cancel。复用两个statement，直接借用当前源Row正文同步绑定目标INSERT，返回后才推进源行；不保留额外Rust正文镜像或按全库大小分配缓冲；临时第二连接及其页缓存是复制期额外成本，不据此声明RSS上限或低配资格。加密、页认证、FULL同步和两阶段授权均保持。

服务新增最前源前缀后的可选`--storage-copy TARGET_REFERENCE HASH`；配置加载先检查四个存储目录及其他owner的实际分离、完整Context相同，再进入同意／worker／listener。`copy storage`沿原匿名管道读取目标root，typed原actor复制并显式close目标，源保持当前。无目标不请求root，缺任一grant不创建目标，错root不访问DB；目标已存在明确拒绝。提交后close失败显式storage_copy_committed_close_failed，入队回复未知仍原监督停机／join，不能重复发送覆盖。

复制／对账仍同步占用原actor；管理请求使用入队前原3秒绝对期限，排队、扫描和回执共用预算，原shutdown及本次取消由同一借用观察器贯穿Pending。最大64MiB或慢盘的单次I/O、已准入提交及收尾仍可能超过回复期限，目标结果可能已提交；同步阶段仍延迟其他actor工作。协作取消不证明I/O抢占、全配额低配资格或无停顿在线备份，不增加线程或扩大期限掩盖剩余资源／调度边界。

取消／撤权／目标失败可能留下私有不完整目标，不自动清理文件或退役健康源；源校验或源事务清理失败才退役源。目标COMMIT未知／目录同步未知及复合清理错误保持明确，成功与未知都不自动切换外部current或废弃旧库。新随机DEK可用于此副本，但DataKey无比较接口；旧源及旧封套仍有效，当前实现不等于完整DEK退役／备份保留策略。完整副本对账／终态交接、受保护启动引用切换及恢复授权对账已有本机实现与证据，见后文及[M2收尾核对](closeout.md)；独立根／封套／最新期待的真实保管与接收确认、目标部署的切换批准和独立当前权威、已泄露根及全局旧副本处置仍待验收。

## 已有副本对账与终态维护交接

本批新增`begin_handoff／PendingHandoff`及服务`handoff storage`。目标只打开已有库，用源／目标短只读快照检查schema、Context、精确Usage，并逐条比较完整record ID／revision／正文及累计计数；两库即使同Usage和同revision，等长不同正文仍拒绝。候选继续独占借源，防止完成比较后源又接受新提交。双SELECT复用并直接借用当前行，不额外建立全库Rust正文缓存；临时第二连接及页缓存仍需资源验收。

目标目录同步和close确认后才最终消费原Host读写两票据，源先Retired再显式close，失败保留原连接／lease。不返回Ready目标，不切换控制引用；成功之后本进程源不能通过读写／lock／unlock／再次交接复活，lease留到原owner显式收尾。目标差异或失败不退役健康源；双方读事务清理都尝试。复制和交接复用私有candidate清理／票据模块，删除被替代的copy专用重复helper，无新增公共故障入口、线程或依赖。

这一步提供安全维护边界：可靠保留新根、封套、引用和独立pin后，copy→handoff→quit，再用目标引用启动新服务并重新供钥／批准。外部current尚未明确发布时，当前服务不接受目标新写，避免旧current重启遗漏目标新提交。成功或结果未知后均不自动选旧源、不重发创建；未知须停服显式核对两库。旧文件／封套不删除，旧根仍可能被外部重新采用；全局撤销、外部current保管与源钥丢失的备份恢复授权没有因这一步自动完成。

服务端与客户端共享可移植的状态与票据规则。新增交接状态、票据与逐条对账不直接使用OS接口，文件lease／私有权限沿现有location和原生backend。当前适配实现gate为Unix，实际通过范围仅本机macOS；Windows文件与控制适配、Linux／NAS以及六客户端的构建／实际运行分别取证，详见[平台矩阵](../../clients/platforms.md)。跨平台不能以移除锁／私有文件／密钥防线或静默降级实现。

## 与受保护启动凭据统一交接

本批复用原启动凭据保存可选精确源引用pin和存储根，明确选择`--storage-credentials REF`，不接受第二份源pin。每次源create／open／cold unlock供独立wrapping key，重新验证原精确快照后立即消费临时根为DataKey；原ControlInput、actor、Engine及Host授权继续唯一拥有各自状态，无root长期槽或新current镜像。目标copy／handoff保持独立目标引用和根。原手工供根是独立明确入口，protected模式错误不回退；具体字段、角色拒绝及实际验证统一见[启动凭据记录](startup-credentials.md#同一启动快照中的存储选择)。该批实际验证及原失败记录保持`.cache/m2-storage-credentials/validation.json`身份，历史索引见下文，不混用旧耗时或资格。

该存储选择批次debug有限观察的320次64KiB更新写p99=4.448ms／max135.590ms，读p99=1.122ms／max1.258ms，WAL峰1,108,312B／23次缩小；32锁循环lock p99=max0.643ms、数据钥封套解封＋冷开库p99=max2.326ms。135.590ms写入长尾原因尚未定位，没有逐样本维护／阶段关联，不归因本轮启动凭据实现或特定I/O。功能断言通过不代表延迟／RSS资格；解封＋冷开库计时也不含受保护启动文件重新认证、pipe供钥或actor往返。完整边界与原结果见上述启动凭据记录，M2-1的同步写／维护调度和资源验收须继续处理该观测，当前出口见[进度](../progress.md)。

## 独立恢复与原解锁钥丢失

当前沿原受保护启动快照增加独立恢复用途；预先保管恢复文件、独立恢复钥和最新恢复摘要后，原启动解锁钥丢失仍可恢复同一授权数据钥及存储根，由新解锁钥保护新的正常启动凭据。恢复不导出root／DEK，不读取原启动文件或猜测数据库当前期待；正常存储供钥仍重新认证恢复所得的精确启动快照，再消费DataKey进入原actor。恢复文件不能直接用于正常load／rewrap／StorageUnlock，离线恢复也不生成管理员proof或Host grant。

既有实际服务旅程在清零原解锁钥后使用真实恢复CLI，再由新服务打开原加密库，验证fresh批准、整体锁／冷解锁及再次批准。授权状态前进后，旧恢复快照不能覆盖或回退当前state；新启动以authorization_state_mismatch明确拒绝。事后新Host未批先拒绝，重新批准后读取原revision2并CAS提交3，重开保持；配置／检查点／存储引用及恢复文件身份保持。3条核心磁盘及默认CLI旅程另覆盖原启动文件实际删除、独立用途／角色判同／两目录lease／保态、精确64B供钥及两方向丢输出unknown后的显式确认，完整行为与边界单点见[恢复记录](startup-credentials.md#独立恢复与原解锁钥丢失)。

## 显式服务建库与事务失败收尾

服务管理增加精确create storage动作，沿原source引用、整文件pin及普通root／受保护启动凭据供钥进入原actor，再调用原Engine::create_storage。库尚不存在时也能在服务内完成首次初始化；外部引用、密钥封套、根和独立期待须预先可靠保管。无写许可不预留文件，已有附着／已有文件分别拒绝storage_attached／storage_exists；open缺失仍拒绝，不自动转建库。创建不授读许可，不启用或广播事件，不建立另一套current。引用生成／确认现由下节正式入口承担；系统保管提供方仍另验。

普通写及初始化复用一个显式COMMIT helper，共享ROLLBACK helper先核查autocommit，只对仍活动事务执行一次回滚。进入显式结束路径时设置DropBehavior::Ignore，删除被替代的消费式commit／rollback调用，避免失败后rusqlite析构静默重试。提交失败保持unknown，普通Store退役、Usage不变；回滚和初始化关闭失败保留组合静态错误。不添加正常事务SQL、IO、后台任务或连接，不改变FULL／加密／最终授权。

原生测试通过安全authorizer拒绝实际SQLite COMMIT／ROLLBACK指令，分别核对次数、活动事务、退役／lease、显式关闭对账及新合法CAS；初始化失败文件不被重新创建覆盖。该fixture位于私有测试模块，原可选同版本rusqlite增加hooks编译能力，生产不注册回调，默认无SQLCipher构建仍不链接数据库；Cargo.lock／第三方版本保持原值。此为真实事务指令拒绝，不能算作文件IO、断电或原生close失败证据。

实际服务测试从无数据库但引用已保管开始，覆盖错钥、缺失open、未批／只读create及整体锁拒绝后空目录，明确StorageWrite同意后建库，已有库与重复附着拒绝，停服新实例open及新Host逐项批准后CAS。typed actor丢reply旅程在原owner join后以同一引用／钥重开对账，不把重复create拒绝当成功证明。原输出unknown／3秒回复等待与监督收尾规则复用；没有增加自动恢复或重试。

以下结果保留上一建库批次的原始身份：6条新增旅程全部通过；最终原生67.769秒退出0：33存储（16私有／4公共复制／4公共交接／9记录）、223事件库／27主程序／49启动，6独立供钥进程及10份实际产物身份核对、两包严格Clippy。原默认完整回归140.144秒退出0：417Rust功能＋1doc／56SDK-Web／148Python（81.962秒）／102Markdown，22真实net、原6忽略0过滤；376源在native及full使用同一源码且执行零漂移，末尾仅Markdown同步另检。证据`.cache/m2-storage-initialization/validation.json`封存原基线／差异／最终副本、命令／日志／产物。复核范围包括 CLI、事务故障和集成测试。

首轮native87.739秒功能通过但写max136.755ms，故在原320次64KiB旅程仅增加一次中点计时和一个最慢样本槽，再完整native复验。最终debug写p99=16.843ms／max119.543ms，读p99=1.218ms／max5.334ms；WAL峰1,108,312B、23次缩小。最慢update136准备2.681ms、最终授权＋提交116.862ms、WAL前后1,095,952B／78,312B；准备含维护／授权／SQL，后段含最终授权及COMMIT，均为墙钟且不能解释fsync／检查点／调度／加密根因。保留原 136.755ms 样本及日志；历史135.590ms也保留。32锁循环lock p99=max0.990ms，解封＋冷开库2.105ms，不含受保护文件／pipe／actor；有限debug结果不是Release、端到端20ms、RSS、饱和或低配资格。初次cache runner因新runners目录缺失在fmt启动前报错，修正后全部实际检查正常，原说明保留METHOD。

## 引用封存与显式确认

StorageReferencePlan先验证公开database／Context／epoch及转义后4096B JSON预算。create固定引用→DB两个短非阻塞lease，拒已有引用或DB名称，再生成一次随机DEK的88B认证封套，复用private_file的私有临时项／同步／不可覆盖安装。confirm独立于create，只锁原引用并严格逐项匹配完整plan，尤其不在密钥封套AEAD中的database字符串；认证后立即释放临时DataKey，原FD及目录同步，原字节／inode／mtime／hash不改。两者都不创建DB或授予Host权限；sidecar及实际DB认证仍由原Store负责。

原load、create、confirm共享ReferenceInput规范解析与唯一database_location解析器，相对数据库路径始终对引用输出父目录解析并保留原字符串，整套目录迁移后可以沿原外部pin重开；不保留第二套路径解析或旧格式。private_file为原StorageReference角色补齐failed／cleanup_failed／unknown／unknown_cleanup_failed和exists，写入预算复用唯一4096常量。未引入新provider／current文件、线程、连接池、根缓存、依赖或版本变化。

正式CLI为--prepare-storage-reference／--confirm-storage-reference，参数是REF DATABASE STORE_ID PLUGIN NAMESPACE MAX_RECORDS MAX_BYTES EPOCH。公开ID／Limits／Context／epoch／两路径词法及JSON预算全部先于精确32B pipe＋EOF；成功完整输出并刷新storage_reference_prepared或storage_reference_confirmed加hash，输出失败明确storage_reference_unknown。主帮助含LF1019B，独立--help-storage为506B，都保持原1024B预算；默认未启用SQLCipher时新入口先storage_feature_required，不读文件／钥或执行worker。

新增3条核心磁盘旅程验证create→确认保态→未批拒／fresh写建库→确认不抢DBlease→整套目录迁移→原pin下新Host分向授权CAS；完整plan／root／运行期pin与篡改／重复字段拒绝后恢复；双方busy、目录alias、已有DB、私有权限／硬链接、转义JSON越限。正式CLI旅程真实断开prepare及confirm的stdout后显式确认原文件身份，再用该正式产物的外部hash／root运行实际服务，未批拒、fresh写创建、停服新实例open及新Host逐向批准CAS／重开。另有默认构建实际CLI旅程保持stdin未供钥，证明feature拒绝先于读取与执行。

最终原生79.584秒退出0：33存储／226事件库／27主程序／50启动，6独立供钥进程、10实际产物及两包严格Clippy；原默认完整回归132.550秒退出0：418Rust功能＋1doc／56SDK-Web／148Python（80.653秒）／102Markdown，22真实net／38默认startup、原6忽略0过滤。377源在native及full一致且执行零漂移，末尾仅同步Markdown另检。首轮native50.395秒因新迁移断言期望/var、实际规范路径/private/var而失败，生产解析正确，仅把预期既有数据库路径canonicalize后完整复验；原失败日志／源码不覆盖。证据`.cache/m2-storage-reference/validation.json`含前后副本／差异／全部尝试／产物身份。已核对默认拒绝、磁盘与实际 CLI／服务调用。

本次有限debug观测320次64KiB更新：写p99=4.213ms／max58.900ms，读p99=1.182ms／max1.270ms，WAL峰1,108,312B／23次缩小；最慢update143准备0.799ms、最终授权＋提交58.101ms，WAL547,992B→626,272B，伴随增长而不是前批样本的缩小。32锁循环lock p99=max0.672ms，解封＋冷开库1.375ms；初次失败尝试的59.101ms写max也保留其原记录。这些样本不解释底层长尾机制，不因本次更短而关闭原135.590／136.755／119.543ms记录，不作为引用入口的性能收益或Release／端到端／RSS／低配及稳定20ms资格。

此确认只证明给定完整plan与root下的既有认证封套，不证明同一个预期随机DEK、外部最新性或DB内容；恢复或正常启动仍必须使用独立保管的当前hash。生成的新钥不能替代旧库失钥恢复，确认也不修改current。系统提供方／可靠当前发布、全局旧副本退役和完整备份政策继续单独闭合，Apple成功供钥及他机资格按原决定保留。

## 单次清理与有界WAL复用

复制源快照改为复用原显式回滚入口；交接为源／目标分别承担一次清理义务，BEGIN尝试前接管，ROLLBACK尝试前清除义务，两侧清理都尝试。目标关闭明确区分“仍需回滚”和“已尝试回滚”，删除失败后析构重复结束事务的路径。源／目标回滚与关闭复合错误保留方向，源失败退役源，目标失败不退役健康源；提交结果未知时禁止重发，保留未知状态。

`Store::close(&mut self)`先退役，原生关闭失败把原Connection交回同一Store并继续持lease；成功关闭也到显式drop才释放目录lease。Engine只在close成功后移除／销毁附件。所有调用方同批迁移，不留消费式close兼容入口；计时测试把drop保留在原关闭计时内。临时候选／构造失败的最终销毁仍是尽力兜底，不能宣称总会返回可恢复的长期owner。

新增5条真实SQLite authorizer拒绝旅程，核对实际ROLLBACK／COMMIT次数、源／目标方向、退役／lease及新owner恢复。另1条父旅程只在3个有界子进程遗留原生Statement，产生真实SQLITE_BUSY，分别覆盖close、lock和交接源关闭；父进程同时要求退出0及精确完整确认行，子进程退出后新Host重新批准、重开并CAS。钥只经匿名pipe，生产Rust与测试均无unsafe；这些是指令拒绝／原生busy证据，不等于文件I/O或断电故障资格。

本轮最初原生回归的320次64KiB更新出现写p99=146.127ms／max166.471ms，最慢准备0.704ms、最终授权＋COMMIT165.767ms，WAL547,992B→626,272B。该样本当时没有线程CPU或系统调用观测，不能事后认定是加密、fsync或调度。随后仅在测试加入线程CPU计时及固定32B只读WAL世代观察，不输出header／salt，关闭计时前释放观察FD；不支持CPU时钟的Unix明确无采样，时钟失败直接失败。

缓存中的独立C观察器按当前Apple SDK精确包装fsync／pwrite／ftruncate、mlock／munlock、getentropy及SecRandomCopyBytes，保持原参数、一次调用、返回值与errno，不读取buffer、SQL、钥或指针。实际符号无NOCANCEL变体；pread／fcntl、调用间空隙及系统调度仍未覆盖，静态SQLite调用不经dyld包装。观测会干扰计时，仅用于归因，不能当性能资格。新63.597ms样本线程CPU约3.068ms，说明大量时间该线程未执行，但不能再细分I/O与调度，也不能替历史166ms定因。

已确认可减少的工作是WAL反复截断／扩容。沿实际官方SQLCipher4.20.0的`wal.c`检查，RESTART保留与TRUNCATE相同的checkpoint、读者等待和同步，后继写仍按FULL同步WAL头及提交。现保留原NOOP及256帧触发，到维护点才沿Location的no-follow／私有regular／单硬链接检查读取长度：不超过2MiB用RESTART，超过继续TRUNCATE，避免大副本长期保留过大高水位。两种成功状态分别精确核对，busy显式返回且健康源可恢复，文件检查失败保留原码并退役。2MiB是复用选择线，不是文件硬配额；路径属性检查不等于绑定SQLite活动WAL的inode，原同euid绕锁边界保持。

同一新增fixture按事先固定的3次无观察器＋1次观察器顺序，对原TRUNCATE与候选各跑原9条records旅程；每次含320次完整64KiB更新／读取／freshHost重开。全部样本保留，没有按结果挑选重跑：

| debug有限观测 | 原TRUNCATE，3次 | 有界复用，3次 |
| --- | --- | --- |
| 写p50 | 1.399–1.484ms | 1.154–1.176ms |
| 写p95 | 3.641–3.970ms | 1.544–1.686ms |
| 写p99 | 10.530–11.094ms | 2.728–4.812ms |
| 每次最大写 | 13.036／35.323／63.597ms | 27.929／8.853／94.720ms |
| WAL峰／逻辑世代重启 | 1,108,312B／23次 | 1,108,312B／23次 |

两次全9旅程观察器的fsync均528次、pwrite均14,051次，mlock／munlock及随机调用计数相同，ftruncate从113降至90；未减少安全与持久化工作。候选94.720ms样本线程CPU约20.360ms，仍有约74.360ms非执行间隔，未解决的最大长尾必须保留。读p99也有波动，未认定读取收益；本次不引入语句缓存、依赖包、预分配技巧、线程、池或逐笔生产诊断。仅原有nix的time能力在开发依赖中供测试计时，Cargo.lock与第三方版本不变。

新增2条真实WAL旅程覆盖多代复用、原生读快照busy后显式结束／关闭／恢复、私有权限破坏后退役及新Host恢复，以及48×64KiB单次完整副本产生超过2MiB WAL、未批不维护、fresh批准／启用后收缩、新CAS与重开；核对`synchronous=FULL`和`cipher_memory_security=1`。这不是64MiB满配额、RSS或低配资格。加解密、授权、格式／完整性校验和有界解压等必要工作须保留并计入对应实际路径成本，不可通过跳过来获得收益；上述WAL历史测量当时未启用记录压缩，不将其成本外推至当前codec适配。

最终原生71.369秒退出0：41存储／226事件库／27主程序／50启动，共344测试、原6供钥子进程及新增3关闭子进程，10实际产物与严格Clippy。默认完整回归187.822秒退出0：418Rust功能＋1doc／56SDK-Web／148Python（81.623秒）／102Markdown，22真实net／38默认startup、原6忽略0过滤；379源在两次检查相同且执行零漂移。最终native写p99=1.733ms／max2.131ms；清理构建缓存后的独立补测p99=1.891ms／max2.239ms，仍不覆盖此前94.720ms或历史百毫秒记录，不是稳定20ms／Release／端到端资格。32锁循环lock p99=max0.689ms、解封＋冷开库1.469ms，不含受保护快照／pipe／actor。

新WAL测试的旧正文未变化、required权限拒绝后禁用／重新批准顺序与借用编译错误分别保留失败记录，修正fixture后完整重跑，未改生产保护。沙盒内回环拒绝后以获准本机执行完整复验；默认回归又遇磁盘仅余125MiB、LLVM明确No space left on device，经批准只清理可重建target/debug的4,180文件／1.3GiB后离线完整重建。源码、原生验收产物及全部历史证据保留；历史没有同时磁盘水位，不能据新故障追溯归因。后续观察器记录前后磁盘可用字节。证据`.cache/m2-storage-cleanup/validation.json`封存所有尝试、对照、源码／二进制及工具身份；同任务只读交叉复核不等于独立安全审计。

## 验证状态与剩余边界

### 历史证据身份

既有通过、失败和成本观察保留原记录，不将旧耗时或资格改写为本批结果：

| 范围 | 原证据 |
| --- | --- |
| 独立恢复／原wrap清零后真实服务重开、复制正文缓冲整理 | `.cache/m2-startup-recovery/validation.json`；原生83.794秒、原full136.790秒；320次debug写p99=4.264ms／max12.318ms，非Release／RSS资格 |
| 受保护快照绑定存储选择／重新供钥 | `.cache/m2-storage-credentials/validation.json`；原生67.564秒、原full134.996秒；写max135.590ms仍未归因，后续未复现不视为已修复 |
| 完整副本逐条对账／本进程源终态交接／新owner恢复 | `.cache/m2-storage-handoff/validation-complete.json`；原生78.287秒、原full135.806秒；完整旅程和10份实际产物身份保持 |

### 当前剩余边界

已有引用准备／确认、服务首次建库、完整副本对账／本进程源终态交接、受保护启动／独立恢复和显式目标选择；单次清理、借用close保留owner及有界WAL复用继续保持。本批位置准入和四个SIGKILL屏障的实际验证见下一节。外部root／最新期待持久提供方、恢复主体政策、独立新鲜度、全局旧副本退役，以及恢复根自身丢失／泄露处置仍未完成；当前文件丢失后的未轮转及两次轮转历史重建已由[单文件备份链](#单文件加密备份与新目录重建)验证；memory_accepted仍只表示内存提交。固定启动入口的本机认证发布已有独立闭环，按[启动交接记录](startup-credentials.md#固定启动入口的认证存储发布)取证，不能把它计为外部最新选择权威。

固定元数据I/O、加解密／授权／FULL同步均计入实际成本；逻辑配额、WAL触发线、250ms busy和3秒管理回复均不是文件I/O硬期限。复制／对账仍同步占用actor，慢盘／大副本调度和第二连接RSS待验。历史135.590／136.755／119.543／58.900／166.471／94.720ms保留各自证据身份，短样本不关闭未归因等待。

FIFO类型不证明匿名端点，目录lease不隔离同euid绕锁。[文件增长拒绝](#文件增长失败与跨进程恢复)已有本机真实COMMIT失败及恢复实证；其余I/O／同步／断电引发的事务结束及关闭故障、任意提交中途崩溃／NAS、大数据混合Release／独立服务端RSS／目标设备饱和／低配与其他设备继续另验；本轮小记录三类Release负载已有[限定证据](#完整保护的数据通路负载)，不重复列为未运行；Apple成功供钥列为待验。

## 普通读写位置准入与进程退出恢复

原生产路径在普通begin_read／begin_write及候选finish／commit缺少Location复核；已持SQLCipher连接并不能证明当前父目录／主库／sidecar仍满足原位置规则。定向红验证确认：准备候选后放开主库权限，原commit仍返回Ok(2)，未拒绝storage_permissions。新代码在开始授权后、任何SELECT／WAL维护前，以及完成原票据初验后复用原Location.verify；写最终授权紧贴COMMIT，读最终授权仍在revision复查之后。失败退役并保留原连接／lease供明确收尾，写候选只显式回滚一次；修复路径不复活旧owner。

新位置测试分离至store/tests/location.rs，覆盖主库／父目录／低帧WAL权限、主库替换、父目录替换及硬链接，包含开始读写、在途Some／None读取、写候选、拒绝回滚计数、授权错误优先及关闭后新Host重新批准／CAS恢复。固定元数据I/O属于必要准入成本，沿原规则而不增加全文件hash、表扫描、SQL或常驻FD；不承诺任意同用户竞态隔离。

新store/tests/crash.rs由一个有界父测试监督四个真实子进程，以普通产品API在写准备／写COMMIT成功、完整复制准备／复制COMMIT成功后报告精确屏障，再由父SIGKILL并确认回收。新owner沿原封套重新认证，未批先拒绝，fresh批准后对账双记录／修订／用量；成功提交丢确认的旧CAS拒绝，不完整副本保留且不能open或create覆盖，使用新的显式目标完成后续复制。单记录CAS修订与全局修订分别核对：两初始记录各为1、全局为3；候选写成功后主记录为2、全局为4，新合法恢复写再各加1，副本保持原快照。

合成根和两个封套经定长224B匿名pipe直接填Zeroizing并检查EOF，路径／mode为公开环境元数据。唯一ChildOwner用非阻塞两输出管道、共享4KiB预算及精确完整屏障监督；实际SIGKILL／reap及两管道EOF确认后才重新打开库，正常屏障和回收各有10秒期限。stdout／stderr检查根原始字节、大小写hex及四段合成正文未泄露，成功stderr必须为空。断言失败的析构kill／wait是兜底，仍受外层检查预算监督，不能声称所有内核I/O或失败清理有硬期限；SIGKILL不执行Rust析构，也不证明OS副本全部清除。不增加生产故障hook、SQL旁路或永久明文文件。

本批先在原代码运行精确定向红验证，3.793秒退出101；修复后4位置旅程3.884秒通过。首次完整原生6.924秒失败于新fixture混淆单记录／全局修订，按原契约修正后四阶段精确旅程4.405秒通过；随后严格Clippy在2.196秒明确拒绝无效drop(stdin)，删除该冗余行后完整复验，不抑制lint或改变生产语义。所有失败／修正／最终源码快照及日志保留。

最终原生91.413秒退出0：46存储／232事件库／27主程序／58启动，共363测试；包含四次真实SIGKILL、原6供钥和3关闭故障子进程，10份实际产物及严格Clippy。原默认完整回归135.386秒退出0：426Rust功能＋1doc／56SDK-Web／148Python（83.641秒）／102Markdown，22net／43默认startup、原6忽略0过滤。387份源码两计划同源且执行零漂移，最后仅同步Markdown并另检；证据见`.cache/m2-storage-reconciliation/validation.json`。同任务交叉复核不等于独立安全审计。

固定320×64KiB成本样本包含新元数据I/O：写p99=1.508ms、max1.909ms，读p99=1.162ms、max1.235ms；WAL峰1,108,312B、23次RESTART，创建5.748ms／重开1.157ms。32次锁循环的lock p99=max0.524ms、解封与冷开库1.170ms，不包含完整受保护快照／pipe／actor通路。加密、FULL、内存保护和Host授权保持；这批debug有限观察不关闭历史长尾，不代表稳定20ms、Release、端到端、RSS、低配、任意COMMIT中途崩溃、文件I/O或断电资格。

## 最后父目录的路径准入

2026-11-07审查发现，原Location在NOFOLLOW前先canonicalize父目录，原始最后父目录链接因此被消除；指向另一合法私有目录的create／copy实际成功，高层引用读取却拒绝，普通API与原契约不一致。原生产两条业务测试实际红：应为storage_invalid_target却得到成功候选，3.401秒退出101，源码及日志保留。

修复先借用components规整末尾忽略语法，以NOFOLLOW打开并保留原目录FD，再规范路径并比较dev／ino。创建／打开／复制／交接统一规则，ELOOP／ENOTDIR均明确invalid_target；不重建路径、不折叠..或禁止所有祖先链接。新增两拒绝恢复旅程覆盖裸链接／重复斜杠／末尾点、无新文件／原字节保持、源不退役、正确路径新Host批准与CAS；另有可信祖先链接正向创建／重开旅程。三条均在完整原生计划通过，长期仍仅原目录FD，初始化只多一个临时观察FD。

该批与固定入口发布同批验证，实际完整计划、性能样本和未验边界由[启动交接记录](startup-credentials.md#固定启动入口的认证存储发布)及[进度](../progress.md)集中维护，证据`.cache/m2-startup-publication/validation.json`；原四个SIGKILL旅程、FULL／页加密／内存保护和Host授权保持。路径观察仍不是VFS原子绑定或任意同UID竞态隔离。


## 复制与对账的请求寿命

复制／备份／交接通过[统一管理封套](../../contracts/host/events.md#管理请求寿命与失效准入)携带请求取消和入队前绝对期限；唯一回复owner在队列失败、放弃、超时、断开及展开时取消本次请求，完整回执后正常结束。等待只用原三秒剩余时间；actor出队先拒绝失效请求，尚未开始的动作不取消其他工作、不提交或广播。准入后的复制／对账沿同一状态继续协作停止，不另建存储专用取消owner。

actor借同一观察器组合请求、原shutdown及期限，Engine转交原Store。begin_copy／begin_handoff强制借用停止观察器，原私有StorageTickets同时保留两枚Host票据和该借用，Pending消费前不更换。目标准入、原生准备、逐条读写、扫描与快照结束及最终Host finish前继续检查，取消返回storage_cancelled且不经check_source；原owner完成单次回滚／close，真实清理错误保持原优先级。最终停止检查及Host双票据finish通过后，COMMIT／源终态关闭不再观察迟到取消，不把成功／unknown／已提交关闭失败洗成普通取消。完整契约见[协作取消](../../contracts/host/storage.md#复制与对账的协作取消)。没有新依赖／版本／unsafe／线程／兼容入口，存储不反向依赖executor，也不安装生产SQL中断handler。

新增六条存储组合旅程覆盖空／满库的提前与准备后取消、真实源ROLLBACK到达时的EOF边界、原生SELECT阶段及单次源回滚拒绝、目标回滚拒绝、COMMIT内部才到达的取消分别保持成功／unknown，以及实际第一条INSERT后停止余下复制。SQLite进度回调可能在prepare中执行，不能仅由回调次数推断行数；handoff允许首次原生信号边界继续，再于下一边界停止，保证经过源rows.next。另一条工作量旅程在原真实加密事务中重入同一copy_records，用仅测试的MEMORY TEMP trigger计数：源两条记录、实际INSERT一条即停止，原owner回滚后不完整目标保留，新的独立目标完整恢复。该旅程不新增生产hook，不用时间阈值控制取消。

新增五条事件／管理旅程覆盖真实三秒回执超时／断开、队列失败／展开与独立后继请求；实际actor在应用执行屏障后排队取消／过期的copy／handoff均拒绝且保持原状态，fresh请求随后成功，源／目标新Engine重新批准并CAS恢复。Engine单独核对活借用多次观察；shutdown由actor同一私有观察器组合测试。没有直接取得“外部shutdown恰在真实actor原生扫描中发生并join”的完整集成证据，不将分层组合、缓冲quit或成功测试称为I/O抢占。

定向存储七项（六新增及一既有）4.218秒、事件库三项9.764秒、控制主程序两项7.655秒通过；定向过滤单独记账。首次完整原生在沙盒内43.334秒失败：55项存储通过，22项网络因临时证书准备或socket的Operation not permitted失败。保留原尝试后，同源获准沙盒外重跑原完整计划79.251秒退出0：55存储／239事件库／29主程序／59启动，共382项，原6供钥／3关闭子进程、4次SIGKILL、10实际产物及严格Clippy保持。原默认完整143.529秒退出0。最后收口仅删除单调用的停止检查转发层，将原体与说明移入StorageTickets同名方法，检查点、次数及清理语义保持；随后以最终代码重新完整验证：native-clean101.096秒退出0，仍为上述382项及原全部子进程／产物／Clippy；m1-clean137.849秒退出0：431Rust功能＋1doc／56SDK-Web／148Python（83.676秒）／102Markdown，22net／44默认startup、原6忽略0过滤。两次早期通过及沙盒失败均保留原身份，不按耗时挑选。397源两最终计划同源且执行前后零漂移，之后仅Markdown同步另检。核对存储核心、事件接线、恢复流程与应用组装。完整方法、原失败／日志、源／差异／产物身份见`.cache/m2-storage-cancellation/validation.json`。

本轮固定320×64KiB存储样本分别保留，最终代码收口未改变工作量或安全设置，不把两次波动归因为该清理：

| 完整原生尝试 | 写p99／max | 读p99／max | lock p99=max／解封＋冷开库 | 实际1/2 INSERT扫描区间 |
| --- | --- | --- | --- | --- |
| native-local，首次沙盒外通过 | 2.923／5.695ms | 1.835／2.264ms | 0.883／2.133ms | 80μs |
| native-clean，最终代码复验 | 2.261／3.748ms | 1.844／2.386ms | 0.674／2.193ms | 82μs |

两次WAL峰均1,108,312B、23次RESTART，lock均32循环。单条实际INSERT后停止的区间还保留定向128μs、受限尝试83μs；全部扫描区间不含目标创建／COMMIT／close，不是完整复制延迟。普通查询／逐消息路径没有新增停止检查，维护仅增加借用观察及本次信号，不复制正文或增加常驻连接／FD；FULL、页加密、内存保护和开始／最终授权保持。没有新增Release／RSS／低配资格，不据短样本关闭历史94.720／166.471ms等长尾。

该批之后的实际受控文件写入失败、原owner清理及新Host恢复已在[下一节](#文件增长失败与跨进程恢复)合并执行，只按实际触发类别取证。复制仍同步占用actor，单次原生I/O／清理不可抢占；外部根／最新摘要提供方、锁定／恢复政策、全局旧副本退役及完整备份继续按M2-1交付单元的共同门槛验收。全部网络仍限127.0.0.1及合成数据／临时证书；Unix实现仅macOS实测，Apple成功供钥与其他设备保留。


## 文件增长失败与跨进程恢复

本批把真实文件写入拒绝、原owner清理及新Host恢复合并验证，沿原Store公开API执行普通更新和完整副本两条业务链。私有file_failure测试模块只有一个默认忽略的精确子进程入口，check_product_storage从原unit产物显式执行六阶段；没有新增原生产接口、故障开关、依赖、线程或测试二进制。原测试Host安装逻辑提取为installed_host，已批准和新未批准Host共用同一manifest构造，删除未采用的扫描名称。

Python的storage_file_failure只复用原Child监督器和一个launcher。所有含秘密子进程在exec前禁core；只有fail阶段忽略SIGXFSZ并将自身RLIMIT_FSIZE软限额设为64KiB，保留原硬限额。父CORE／FSIZE／信号配置前后核对不变，普通后继进程仍可越过该合成限额写文件。每个子进程至多十秒并受原总期限限制，stdout／stderr合计8KiB；回执精确、exit0、stderr空及原owner完整回收同时成立才接受。

root32B及两份独立sealed hash各32B经精确96B匿名管道输入并验EOF，原根及输入缓冲使用Zeroizing，Python帧及受监督输出在结束路径清零。封套只保存88B认证密文，输出只含固定回执和公开hash；临时目录0700、文件0600／euid／单硬链接及精确名称集合、16MiB文件预算、明文SQLite头、原根及大小写hex、合成正文和上下文均核查。没有真实用户数据、秘密argv／env或明文持久文件，不据自有缓冲清零承诺OS／第三方全部副本消失。

prepare-write正常建库提交原值并闭库，fail-write先以无秘密独立write_at探针实际确认EFBIG，再认证原Store、读旧值并成功取得64KiB更新的PendingWrite；原最终Host授权后的COMMIT准确返回storage_commit_unknown。Usage不增、原owner Retired且新读写拒绝；限制仍生效时显式close，lease继续拒第二owner直到drop。独立recover-write未批先拒，fresh批准后核对原值及单记录／全局revision／条数／字节，合法CAS成功、旧CAS拒绝，冷重开再核对。

prepare-copy正常提交四条各64KiB记录并闭库。fail-copy认证全部源记录，原begin_copy成功准备完整副本，目标COMMIT准确返回storage_commit_unknown；健康源保持Ready、全部值／revision／Usage不变，残目标open拒schema_failed、create拒exists，源在原限制下显式close并保lease至drop。recover-copy以新Host先拒再批准，原失败目标保留身份、内容hash及mtime；恢复副本改用独立新目录和重新随机生成的DEK。新sealed先create-only保留并同步文件／目录，再用预先取得的独立hash认证解封；完整副本、新CAS／旧CAS拒绝与冷重开均对账，原两封套始终保持。

两条Python监督旅程首次0.726秒通过（测试体0.465秒），实际六阶段首次4.893秒全部exit0且stderr空，两个失败均已越过普通begin而准确发生在COMMIT。源码没有允许多个错误的宽泛集合或放宽断言。最终native-reviewed 74.735秒退出0：55存储／239事件库／29主程序／59启动共382项常规测试，另执行新增六阶段，原6供钥／3关闭子进程／4次SIGKILL／10产物及严格Clippy保持。原unit列表中一个pipe入口默认忽略，随后显式执行六模式，不作为常规项重复计数。默认m1-reviewed 139.751秒退出0：431Rust功能＋1doc／56SDK-Web／150Python（85.062秒）／102Markdown，22net／44默认startup、原6忽略0过滤；400源两计划同源且执行零漂移，末尾仅Markdown同步另检。方法／前后源／差异／尝试日志和产物身份见`.cache/m2-storage-file-failure/validation.json`；同任务交叉复核不是独立安全审计。

首次完整原生native-final 88.945秒失败于既有checkpoint启动旅程：55存储／239事件库／29主程序及58／59启动通过，原本预期worker_exited却观察worker_deadline_exceeded；诊断为exchange1000ms、spawn0ms、请求1612／1612、响应0、无EOF且未观察退出。该fixture是写两个元数据文件后exit7的shell，并非Python；失败断言在marker检查之前，无法从现存日志确定卡住位置。新增限额旅程在全部Cargo阶段之后，该次尚未执行。同一产物、原精确测试及期限的预定三次复验2.781秒通过（测试体2.611秒，各过滤另58项）；最终完整原生也通过。没有调整期限或断言，原失败保留为原因未明，不能由未复现宣称修复。

首次默认m1-final在Python临时夹具创建时遭遇宿主ENOSPC，检查体报告exit120，外层结束记录也因ENOSPC写失败、runner exit1；原启动记录／400源快照／日志及独立incomplete-m1-attempt.json保留，耗时及清理结果标为未知。整理仅对9,880份相同归档源码使用APFS克隆共享，逐份重验SHA／单硬链接，操作保持权限／所有者／时间戳；逻辑共享555,075,822B，可用空间从154,009,600B升至737,280,000B。活跃代码、原生产物／Release、日志和历史验证记录未删除或改写，上一验证／397基线源及10当前产物重新核对后，才同源重跑默认完整计划。此环境故障不是产品数据库ENOSPC恢复资格。

固定320×64KiB的debug样本均保留，不能按最终通过挑选耗时：

| 尝试 | 写p99／max（ms） | 读p99／max（ms） | 32循环lock p99／max（ms） | 解封＋冷开p99／max（ms） |
| --- | --- | --- | --- | --- |
| native-final，后续startup失败 | 2.071458／3.977000 | 1.482875／1.882958 | 2.378125／2.378125 | 1.298333／1.298333 |
| native-reviewed，完整通过 | 2.230709／2.541625 | 1.619542／1.962542 | 0.625834／0.625834 | 2.499250／2.499250 |

两次WAL峰均1,108,312B、23次RESTART。生产核心未修改，不将波动归因于本批优化，也不关闭历史94.720／166.471ms长尾；没有新增Release／浏览器端到端／RSS／低配资格。

本机观测只证明内核文件增长限制生效时，原业务COMMIT拒绝并沿原清理／新owner恢复。已核查缓存官方SQLCipher4.20.0的unixWrite：EFBIG通常落入SQLITE_IOERR_WRITE，ENOSPC／短写才走SQLITE_FULL；Store已转换为静态错误且cleanup可改native状态，未直接测得本次产品错误的精确原生子码，不把探针errno当作SQLite读取。没有声称磁盘耗尽、fsync／close错误、断电、任意故障点或NAS资格，也不把本次恢复旧值推广为所有unknown已回滚。原FULL／加密／内存保护／Host授权不变，普通运行路径没有新增开销。

后续已沿[外部提供方管道交接](startup-credentials.md#外部提供方管道交接)接通用途／状态／独立pin及根，外部身份／保管后端／最新权威仍未验收；已复用该边界实现[单文件备份与未轮转新目录重建](#单文件加密备份与新目录重建)，其他文件I/O／同步／断电类别继续各自保留门槛，不能借本批关闭。两次轮转历史备份组合已由后续完整链验证；全局旧副本退役、恢复根丢失／泄露、同步actor／RSS及历史长尾仍按M2-1出口推进；M2-2任务／组合出口另行验收，当前状态见[进度](../progress.md)。Apple成功供钥和其他设备继续保留，全部网络只127.0.0.1。


## 单文件加密备份与新目录重建

`backup storage`沿既有`--storage-copy`目标引用、独立32B目标root和typed原actor执行；未配置目标或缺读／写批准时拒绝，目标不会变成当前库。新的`PendingCopy::commit_backup`复用原完整副本、独立DEK及COMMIT最终授权，随后对临时目标执行严格TRUNCATE检查点、显式close、私有单链接／同inode／无sidecar检查。持原lease对同一main FD同步并以固定16KiB缓冲流式计算SHA256，初始长度＋1限制读取，前后核对长度／mtime／inode，再同步目录；收据以同一Host新读写票据最终授权。成功`storage_backup_ready HASH BYTES`只包含公开的精确密文hash及长度，不导出DEK或改变原库、授权状态、事件ACK和current。

COMMIT前沿原取消、绝对期限及Host最终授权；COMMIT后不能追溯取消或宣称回滚。检查点busy／失败、关闭失败、文件异常、同步未知及收据授权失败全部明确保留“副本已提交”，前置失败与关闭失败同时发生时组合报告。原文件不删除、不覆盖、不自动重做，丢失回执按原监督停机／join后显式对账。成功关闭不能单独当作检查点证明；备份接口只在严格检查点、无sidecar及同步均成立后交收据。该维护操作仍同步占用actor，单次I/O与提交后清理不可抢占，不证明在线无停顿或全配额低配性能。

当前状态重建的必需集合如下。所有owner停服并明确提交后才封存，签名配置／ready检查点与状态的跨owner一致性通过原预检重验，不宣称六文件原子快照。相对database路径相对引用父目录解析，保持相对布局即可在新目录消费原引用及密钥封套，不重写路径或导出钥。

| 保管项 | 恢复前校验与责任 |
| --- | --- |
| 独立备份数据库main文件 | 独立保留的备份SHA256及长度，原SQLCipher完整性／schema／Context／revision／用量复核；成功备份不需要WAL、SHM或journal |
| 精确存储引用 | Recovery载荷中绑定的独立reference pin；保留原相对布局、Context、epoch及DEK密文封套 |
| Recovery启动快照 | 独立恢复hash、部署ID及Recovery用途根；显式恢复到新正常wrap，不允许直接serve或回退正常用途 |
| 签名配置和ready检查点 | Recovery绑定的原信任根／配置期待，以及原签名、ready和固定状态ID校验 |
| 当前加密授权状态 | Recovery绑定的状态期待及原AEAD／规范／修订验证；保存Allow不产生新Host grant |
| 仍需保留的授权历史归档 | 有轮转历史时须一并保留其精确密文及独立保管记录；按最新前段到最旧显式完整链核验，全部档位于同一实际私有目录、单次至多256档；当前段可启动不等于完整历史已备份，不静默删除原历史 |

独立恢复根、当前Recovery hash、DB收据及外部保管记录须在这套文件之外可靠保管。TLS身份和已准入代码由部署方另行供应；新TLS身份的客户端信任另行建立，不能把旧TLS私钥或真实用户明文塞入这套文件。失去恢复根或必需密文时明确不可恢复，不生成替代数据钥打开原库。原库移除／测试缓冲清零不等于设备安全擦除；旧副本、旧恢复根泄露／退役及全局最新权威不由该本机流程解决。

本轮新增4条原生旅程和1条实际服务重建链；最终native-final 97.555秒退出0：59存储／244事件库／29主程序／61启动共393项，原6供钥／3关闭子进程／4SIGKILL／六文件增长阶段／10产物及严格Clippy保持。默认m1-final 143.765秒退出0：437Rust功能＋1doc／56SDK-Web／151Python（83.868秒）／102Markdown，22net／45默认startup、原6忽略0过滤。406源两最终计划同源、执行零漂移，之后仅Markdown同步另检。首次路径拼写断言及默认feature的Clippy失败均修正后完整复验，原记录保留。复核覆盖 Engine、actor 和 CLI 的接线、存储的 4 项流程、实际重建及资源所有权。完整源／差异／日志和10原生产物身份见`.cache/m2-backup-reconstruction/validation.json`，当前状态统一登记于[进度](../progress.md)。本机新目录重建仅证明当次被独立选定的合成文件集足以恢复当前状态；历史归档完整保管、外部身份／ACL与保管后端、其他设备、断电／NAS、Release及资源验收各自保持门槛。

后续本批将同一重建链扩展到两次完整轮转：六项当前文件加两个精确历史档在新目录恢复后，通过显式`--verify-authorization-history`核验完整前段链，遗漏／重排／重复／损坏明确拒绝；归档暂时隐藏仍能正常启动，随后原proof／freshyes／新Host数据与CAS复核保持。新增生产核验、6核心／1原生真实恢复／2默认CLI旅程及当前双配置完整回归见[完整历史核验与轮转备份重建](authorization-archive.md#完整历史核验与轮转备份重建)，当前身份为`.cache/m2-history-reconstruction/validation.json`。上段未轮转结果保留其原身份；历史集的本机重建缺口现已关闭，外部提供方／独立最新权威、恢复根丢失／泄露处置及全局退役仍未验收。

## 供钥语句的临时所有权

2026-11-07核对锁定rusqlite实现发现：即使原`x'64hex'`参数在Zeroizing中，`pragma_update`仍将它转义进普通SQL字符串。现由engine层在一次精确预分配的Zeroizing字符串内构造完整固定`PRAGMA key='x''64hex''';`，直接execute_batch，成功即释放；错误仍映射原`storage_key_failed`。与旧helper的SQL转义语义一致，继续使用原始DEK，没有改成口令、放宽SQLCipher FULL或提供裸SQL／密钥接口。

此改动消除便捷封装必然新增的普通Rust副本；正常execute_batch准备路径借用原SQL，但SQLite原生prepare／statement及部分第三方错误路径仍可能复制，不能据此承诺所有副本擦除。真实create／open、锁／冷解锁、复制／备份、故障／恢复与新Host重开沿原产品原生计划验证，证据统一在进度E-SECRET-OWNERSHIP-01与`.cache/security-ownership-review/validation.json`；会话同类整理见[主体记录](subjects.md#登录与会话秘密的临时所有权)。没有新依赖、版本、连接、线程或逐笔存储处理。

本批完整默认回归与产品原生计划基于同一428份冻结源码，分别154.030秒及120.535秒退出0。原生59存储／273事件库／29主程序／64启动共425常规测试、原供钥和关闭故障、四SIGKILL屏障／新进程恢复及文件增长失败恢复全部通过，11份产物身份已记录。此次未新增存储测试或成本基准，复用现有真实业务链验证密钥语义；内存记录的压缩／有界解压原回归也随完整计划通过。
