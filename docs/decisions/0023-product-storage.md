# ADR-0023：独立可选SQLCipher受控记录与供钥适配

- 状态：Accepted（当前Unix受信Rust记录与供钥子能力取舍；原Engine／逐项管理和实际服务供钥／完整副本／单文件备份及未轮转／两次轮转历史新目录重建已通过显式原生及默认完整回归）
- 日期、最近核对：2026-11-07
- 关联：R-06／R-11／R-12／R-15／R-16／R-21，O-02／O-04／O-08；[M2交付单元与退出边界](../development/roadmap.md#m2步骤与依赖)、[原M1参考契约](../contracts/host/encrypted-storage.md)。
- 内部评审覆盖 Engine 与 actor 的组装、复制和 COMMIT 故障、服务配置拒绝路径及原生工具。[实现与验证记录](../development/m2/storage.md)同任务复核不是独立安全审计。

## 问题与约束

已有内存记录、启动凭据及独立SQLCipher参考，仍需可供受信宿主组装的多记录、命名空间、配额、持久版本及消费式供钥适配。直接搬迁参考工具会带入固定合成表、plugin、标记和macOS后端假设；将数据库直接接到通用core／JS又扩大依赖与受保护入口。公共原始DEK参数也不能表达密钥封套已认证和目标绑定，调用方容易混用不同Context的钥。存储必须保留独立权限、开始／最终复核及显式未知恢复，不以密钥封套认证或解锁成功授予权限。接入已有事件Engine还须复用其唯一Host，并同步修正只支持单项AppHandle的管理映射，避免存储权限误授予扩展或出现已经提示但未授予的能力。

## 选项与依据

| 方案 | 结果与取舍 |
| --- | --- |
| 继续扩充固定合成工具 | 可保留原生／故障机制证据，不能提供产品namespace、多记录及配额边界 |
| 将数据库默认接入通用core | 扩大原生构建与运行依赖，违背当前高内聚、可替换和精简热路径要求 |
| 独立可选SQLCipher记录适配 | 采用；复用成熟引擎与现有授权／事务机制，显式构建原生能力，受信调用方固定目标与namespace |

2026-11-06经Zetetic官网及官方仓库最新发行接口核对，SQLCipher4.20.0／rusqlite0.41.1为稳定最新发行，本批沿已核验SQLite3.54.1／libsqlite3-sys0.39.1及原生构建。官方公开公告查询为空，不等于无漏洞审计；维护来源、实际内核、许可和复核记录集中于[实现记录](../development/m2/storage.md#官方维护来源与许可证)。

## 决定

采用独立`ekdys-storage`，默认features为空，仅显式`sqlcipher`及Unix启用原生与供钥实现。事件服务仅在同名可选feature中依赖存储并组装原Engine；通用core、默认事件构建和JS不反向引入数据库能力，不开放裸SQL、Connection、数据钥或路径给插件。`Context`在数据库之外指定存储ID、plugin、namespace及逻辑Limits，namespace不是主体ACL，当前授权仍由Host唯一决定。

公共供钥入口收敛为`SealedKey::generate(root,&Context,epoch)`与`SealedKey::open(ciphertext,&expected_hash,root,&Context,epoch)`。generate在库内生成随机DEK，返回精确88字节封套：8字节`EKDYSKEY`、32字节随机salt、32字节DEK密文及16字节认证tag；不返回明文DEK。open要求外部32字节高熵wrapping root、独立整份密文SHA-256、完整Context及非零epoch；先检查格式和期待，再认证，成功仅返回不透明DataKey。`as_bytes`／`hash`只暴露密文及非秘密引用，不提供公共原始DEK导入、导出、getter、Clone或Debug。

封套使用项目已有ring的HKDF-SHA256与ChaCha20-Poly1305：独立用途域、Context绑定和epoch参与子钥派生，AAD同时绑定固定头、salt、Context及epoch，每次生成重新取得salt和DEK；派生子钥使用固定零nonce。Context绑定以独立域和明确字段长度覆盖存储ID／plugin／namespace／两个配额。该机制使用高熵根封装并保护DEK，不提供口令加固、外部root保管或数据库快照新鲜度。epoch属于外部密钥封套代次，不能充当记录修订或完整防回退权威。

创建与打开使用不同入口，均消费DataKey，和unlock一样在任何文件操作前检查其Context绑定；错绑定返回storage_key_context_failed，不保留原始DEK公共签名。严格格式不保留缺失／旧格式兼容或自动修复。创建是写入，文件预留前、原生准备后及schema事务提交前分别复核原票据；打开只验证数据库，不授予。单连接／目录lease与独占候选限制并发；显式lock关闭原生连接保留lease，Store不保留root／DEK槽／封套，unlock必须重新解封并消费DataKey，复用严格open校验／锁前Usage，不授予Host许可，Retired不可解锁。每记录版本及逻辑计数同事务更新，读取最后复核才交付，写入COMMIT前最终复核，失败显式回滚／未知／退役，不自动重试或恢复旧grant。

普通读写以原Location规则在开始授权后及完成初验后观察实际位置，写最终授权仍在COMMIT前、读最终授权仍在revision复查后。采用借用原Location给PendingWrite以保留单一owner，不复制FD或新增状态表；位置拒绝退役，写候选走原单次回滚。其固定元数据I/O为必要安全成本，不能用原连接存在替代路径检查；它仍不是VFS原子路径绑定或同UID攻击隔离。真实SIGKILL屏障测试放在私有模块，不增加生产故障接口；COMMIT和业务确认分别对账，不以API前后测试冒称任意断电覆盖。

文件／原生／模型／密钥封套认证／记录事务职责分别由location／engine／model／keys／store承担；keys只提供定长bytes API，不拥有密钥封套路径、文件写入、外部最新期待、Host或控制通道。只读认证与配置写模式分阶段，错context不能先切换journal。SQLCipher缺失或保护配置不符明确失败，无系统SQLite或明文回退。每记录64KiB，显式记录数／总正文配额，打开单次有界核对，写入O(1)更新计数；不增加后台线程、队列或通用注册框架。

Engine的独立storage模块只负责原Host与至多一个长期附着源Store的受信Rust组装，提供显式create／open、受控read／write、重新供钥unlock、完整copy、单文件backup收据、终态handoff及close；应用plugin必须匹配外部Context。Engine不保留封装root或密钥封套文件，不自动替换数据库。copy在临时独立目标连接中一次提交原schema／Context／全部修订与用量，复用逐条有界正文；原Host读写两票据最终复核，源保持当前，目标失败不退役健康源，不用ATTACH／原地rekey／活动WAL文件复制。handoff只核对既有副本，双快照逐条完整比较后确认目标关闭，再最终授权并终态关闭源；不返回可写目标或在外部current发布前接受目标新写。应用包保留AppHandle，额外StorageRead／StorageWrite仅允许显式原生feature下的optional／self声明；扩展准入不变。

复制／对账的停止观察器以强制借用回调贯穿begin与Pending消费，存储不反向依赖executor，不增加中断原生SQL的handler。控制调用方复用原Cancellation并持独立绝对回复期限；actor只组合本次信号、原shutdown与期限，Engine同步转交。停止只阻止尚未准入的后续扫描和提交，原Host双票据、单次回滚、FULL同步、提交未知及源终态关闭均保持原owner。已准入的COMMIT或close不追溯取消，三秒不是I/O硬期限；不为此增加线程、连接池或通用任务框架。

管理沿原权限及持久提交owner收敛为携带精确capability的ApproveApplication／RevokeApplication，删除旧单权限类型。`approve app`只申请AppHandle，新增`approve/revoke storage read|write`逐项路由原应用，持久PermissionKey由同一已准入包及所选能力构造；不把所有非AppHandle能力当扩展，也不增加授权镜像。Deny先撤后存，Allow先存后授予，freshyes及部署上限不变。存储单项决定不主动清应用state／view或取消扩展，但沿原plugin generation使旧票据失效，不承诺保留其在途提交资格。

整体锁按原Host锁→取消工作／清state与view→Store.lock顺序执行，失败保持Host已锁并明确返回。Host解锁不自动取得DataKey、冷解锁库、启用应用或恢复grant。正常actor收尾无论扩展清理结果如何都尝试显式关闭附着Store，按扩展错误优先、再存储错误报告；异常Drop只作终态兜底。数据库提交仍与原事件内存提交分开，不改变memory_accepted、不隐式发布事件或保存原应用state。

新增backup仍复用copy及原双授权COMMIT，只在临时目标严格TRUNCATE检查点、close、同lease数据库主文件FD同步／流式SHA256和目录同步后，补充最终授权交付hash／长度；不直接复制活动WAL，不把close等同检查点证明。原路径／封套可保持相对布局随备份重建，无需导出DEK或新增重定位接口。本机未轮转六项当前文件集已在删除原部署／清除正常根后独立恢复并重新proof／freshyes／CAS；适用范围及实际结果见[备份记录](../development/m2/storage.md#单文件加密备份与新目录重建)，两次轮转历史现已随同备份重建并显式核验完整链，复用原状态owner／私有文件／轮转基线，不增加正常启动扫描；根泄露／丢失及全局退役保持未验收。

## 后果与重新评估

新适配与独立参考验证分别维护有效格式与职责，不能借旧工具结果声明新产品恢复完成。受信外部owner仍须负责高熵root、密钥封套和独立hash／Context／epoch的可靠保管与当前期待交接，并在建库前完成密钥封套保留。当前公共API不负责保存或确认这些文件；显式原生serve可固定一个外部pin认证的源引用和可选独立目标引用，再显式open／unlock／copy／backup／handoff经原ControlInput供相应root，控制owner只交DataKey给actor；不自动附库或提供HTTP／JS数据库入口。Approved启动只授AppHandle／扩展原事件能力，存储始终另行逐项freshyes，避免可选权限拒绝阻止应用启动。私有跨进程夹具只验证字节接口与真实SQLCipher、Host的组合；原Engine组合已有实测，当前批真实serve的供钥和重启旅程结果在实现记录独立登记。密文及其全部外部期待一同回退不能检测；重新generate产生不同DEK，不是旧库恢复，并不自动实现旧密钥封套撤销；完整加密副本、本进程终态交接、本机固定启动入口发布和单文件备份／未轮转及两次轮转历史新目录重建均有各自实证；独立最新权威及全局旧副本退役仍须独立确认。完整主体ACL、系统保管、恢复根丢失／泄露与旧根退役须在对应接入前落实，Apple成功供钥及其他设备保留项继续独立。目录lease与私有密钥封套检查不承诺对同euid恶意代码隔离，逻辑配额和busy等待不承诺磁盘／I/O硬期限；提交准入后自然TTL变化不能追溯撤销已提交结果。

SQLCipher为BSD-3-Clause，rusqlite／libsqlite3-sys／nix为MIT，zeroize为Apache-2.0 OR MIT，ring为Apache-2.0 AND ISC；ring仅随显式sqlcipher feature进入该适配。原生库分发及许可证随产品打包复核。升级需从官方维护者核对版本／公告并重新运行实际内核、保护配置和授权／恢复验证；其他原生后端不能凭接口可编译自动获得平台资格。若业务需要跨namespace事务、异步调度、大对象或不同可靠性保证，应按实际用例重新评估窄适配，不提前扩成通用数据库平台。

## 当前验证

各批次证据与本轮结果由[实现记录](../development/m2/storage.md#验证状态与剩余边界)和[进度](../development/progress.md)统一维护。原适配器／Engine接线／运行期控制及完整加密副本分别按实际产物取证，不能借其他批次通过或固定参考工具的恢复资格。当前服务接线增加原ControlInput的精确二进制root读取、StorageReference私有文件owner、typed携钥actor动作及真实serve复制／重启、目标COMMIT失败与源恢复旅程；同任务交叉复核不等同独立安全审计，Accepted也不表示M2-1交付单元已验收。
