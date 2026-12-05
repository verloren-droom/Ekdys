# M1 独立内存供钥组合记录

日期：2026-11-03；环境为macOS ARM64、Rust/Cargo1.87.0，本地项目缓存、锁定离线。行为见 Reviewed [保护契约v4](../../contracts/host/data-protection.md)，取舍见 [ADR-0012](../../decisions/0012-memory-protection.md)。仍为受信Rust合成验证；M1未完成，实际状态统一在 [进度](../progress.md) 登记。此前提交及Host绑定的证据保留于 [保护记录](protection.md)。

## 记录附加认证数据的固定归属

2026-11-04，RecordStore将构造后不变的附加认证数据（AAD）编码一次并私有持有，begin_read/write借用同一字节，删除每次读写的context拼接和仅为拼接保留的record_id字段。plugin仍供Host实时授权使用；原编码迁为唯一私有associated_data函数，domain、版本字节、plugin/record的u16大端长度及内容保持。构造验证、owner一次绑定、锁定/Host/票据/版本检查及nonce消费顺序均未改，无公开可变上下文或授权缓存。

既有完整旅程保留：固定AAD expected和wrong-plugin均为独立字节字面量；wrong-record故障改为临时替换唯一私有AAD，仍经实际begin_read认证失败，恢复后继续合法读写。两处nonce探针仅改为借字段，没有新增镜像测试或伪造缺陷红测。保护模块14项定向通过，覆盖错目标/篡改、锁定、撤权、旧Pending、冲突、失钥和新操作恢复。最终默认并行workspace190项非网络功能＋1doc通过，保护14项及startup7项包含其中，13真实网络过滤、1独立性能忽略；格式、all-targets Clippy（-D warnings）及锁定离线Release通过。每条检查均有180秒外层监督和finally进程组回收，未报告遗留后代。

取舍是每Store持有至多191字节AAD，比原record内容最多多保留127字节，换掉每次读写的一次临时分配与拼接；这是元数据内容边界，不是总内存或延迟测量。key.rs、KeyOwner、算法/nonce、能力、公开API与0.1.0保持；两个宿主仍不依赖此独立内存模块，没有接入数据库、JS记录调用或持久化。最终检查、精确基线/差异、六包指纹及产物摘要见`.cache/record-context/validation.json`。已核对迁移后的测试及实现边界。真实网络、浏览器、性能或外部研究本轮未执行；历史期限/长尾、正式身份/密钥恢复/存储/隔离及M1出口继续开放。

## 所有权与职责

KeyOwner与记录所有权分开：调用方分别持有Host、KeyOwner、RecordStore，记录不保活供钥对象，begin/finish每次显式借入同一个owner。没有把持久化提前包装成内存实现，也没有引入Provider trait或通用恢复框架。

| 模块/对象 | 唯一责任 |
| --- | --- |
| `record_store.rs` 的RecordStore | 创建Host与KeyOwner身份绑定、固定plugin及构造一次的私有AAD、唯一当前版本/密文；record目标仅保留于AAD，检查后库内提交或交付，不持钥或锁定gate |
| `key_owner.rs` 的KeyOwner | 独立随机钥的创建与进程内身份、一次绑定、锁定及epoch；Store只保存身份值，不持owner引用或Arc |
| `key.rs` 的私有MemoryKey | 既有系统随机钥、标准ChaCha20-Poly1305、唯一单调nonce及有界缓冲；本轮密码实现未改 |
| PendingRead/Write | 开始Store身份、owner epoch、记录版本、Host票据及私有候选；不保活上述对象，拒绝不交付明文 |

一个owner生命周期只绑定一个Store，new需要独占借用owner；验证record/已安装plugin、重复绑定及Store身份分配后，构造完整Store，最后设置绑定。无效目标不占用，Store结束生命周期也不解绑。同一钥不扩展到多个Store/Host，避免无需求的共享作用域和注册表。另一个owner即使已解锁、epoch相同、Host授权有效，也不能接管；错误在缺失探测、密码及nonce操作前暴露为 `protection_wrong_key_owner`。

锁定/epoch由KeyOwner唯一管理，Store不保留第二份状态。锁定后新操作及在途完成拒绝，重新解锁后旧epoch不复活，原owner的新操作可继续读取原记录；重复unlock幂等。结束原owner生命周期后，旧Store仍可保留密文，但新造钥不能读取、覆盖、完成旧结果或将其当空数据初始化。新owner只能创建自己的独立新Store，不是旧数据恢复。

旧Store内自造钥和lock/unlock入口已删除，所有测试同批迁移，无兼容别名、公开密文安装或unchecked读取。begin_write现在只借用Store，seal独占借用KeyOwner；真正提交独占Store。无新增第三方版本、线程、轮询、共享锁、后台任务或快照副本；对象总数仍由受信调用方限制。

## 记录读写的独立授权

2026-11-03，内存记录接口改为独立的RecordRead/RecordWrite。两种公开操作在begin和最终提交/交付分别固定对应权限；AppHandle、解锁、启用或另一个方向的授权均不能代替。可选写撤销后新读仍可继续，反向同理；Host全局授权代次仍使两类旧票据失效，到期由对应能力复核。仅声明新能力不会开放JS调用，SDK的本地PluginAction已限定为echo/status，Rust入口也拒绝其他能力。

代码整理将RecordStore实现和唯一Store计数器从lib.rs移到私有record_store.rs，原私有测试随实现迁到record_store/tests.rs，独立权限旅程位于tests/access.rs。没有第二份实现、权限缓存、nonce序列或为了测试增加的公开入口；KeyOwner/MemoryKey职责和密码算法保持。

旧AppHandle单权限旅程实际以“operation unexpectedly succeeded”失败，证明旧路径可以准备记录写入；新实现明确Undeclared并保持首个nonce为0。保护模块14项通过，包括3条新旅程：AppHandle拒绝后显式批准恢复、只写→双权→只读→只写→恢复、交换Pending票据后最终方向拒绝；已有9条Store及2条MemoryKey旅程继续执行。core到期测试用同代次直接改变期限覆盖读写，无紧迫sleep；27组共用manifest核对Rust/TS声明。

当前命令、最终检查与启动失败统一见[进度](../history/evidence.md#当前证据与未验证)，原始日志在`.cache/record-permissions/`。本次增量仅做代码复核，测试未独立执行。该切片未新增依赖、线程、常驻资源、数据库或磁盘落点；0.1.0及现有协议/契约版本保持。当前无正式主体认证/独立可信根、JS记录调用或持久恢复，不关闭F-02/F-04；性能、低配与真实网络资格未取得。

## 此前供钥切片的验证

保护crate **11项通过**，包含迁移后的9条Store操作链及原2条MemoryKey测试，定向命令 `CARGO_HOME="$PWD/.cache/cargo" cargo test -p ekdys-protection --locked --offline`，日志 `.cache/key-owner-tests.log`。Store旅程覆盖首次批准/锁定/空记录/边界、竞争编辑/旧读、供钥锁定与移动、真实失钥、Host撤权/停用/重装、完整性失败、错Store/owner与epoch耗尽、同名跨Host，以及版本耗尽。

新增失钥旅程用词法作用域结束原owner所有权，分别覆盖空Store和已有记录；保留Store及Pending后，替代owner锁定/解锁状态下的新读写、提交和交付均拒绝。原记录的完整nonce、密文及版本保持。替代owner随后创建自己的新Store，首写nonce为零，证明此前拒绝没有消费其nonce；原owner尚存时的另一旅程也验证错owner拒绝后原owner正常恢复。没有为测试增加生产Drop、时钟或恢复入口。

这项能力在旧API中不存在，不把无法编译旧调用写成行为红测。对 guard 做了如下变异测试。仅临时移除owner身份检查，在两个已解锁且epoch相同的owner下完成旧PendingWrite，错误提交实际成功，测试以“operation unexpectedly succeeded”失败，退出 **101**，日志 `.cache/key-owner-identity-red.log`。正确guard随后恢复，最终workspace重新验证通过。该证据说明完成操作不能只核对锁定/epoch和Host授权。

| 检查 | 结果与日志 |
| --- | --- |
| workspace非网络回归 | **145项功能＋1项文档测试通过**，0失败、18项net过滤、1项独立性能忽略；`.cache/key-owner-rust.log`，命令为`cargo test --workspace --locked --offline -- --skip net::tests`并使用项目CARGO_HOME |
| 格式与Clippy | workspace格式、all-targets `-D warnings`通过；`.cache/key-owner-format.log`、`key-owner-clippy.log` |
| Release与依赖方向 | 锁定离线workspace Release通过；`.cache/key-owner-release.log`；当时两个宿主的正常依赖树均未引入独立保护模块，见`.cache/key-owner-dependencies.log` |
| 文档 | 65份Markdown必需文件及支持的本地链接/锚点检查通过，见`.cache/key-owner-docs.log` |

定向11项已包含在workspace计数中，不重复累加。SDK/Web、Python、包策略和参考产物未改，本轮未重跑SDK、Python全量、独立CLI探针或性能目标。源/产物摘要、命令及未测范围统一保存在 `.cache/key-owner-validation.json`。

迁移后的测试覆盖身份、一次绑定、nonce 和生命周期。复核了契约、生产顺序及最终测试，未发现阻断问题。检查曾指出测试显式drop无自定义Drop的owner触发Clippy，已改为自然词法作用域，没有压制警告或加生产析构副作用。代理属于同一协作任务，不是独立安全审计。

2026-11-03最终交叉复核后，保护契约v4登记为Reviewed：仅覆盖受信Rust调用方、正常单进程生命周期、合成数据、内存单记录、具体KeyOwner终身一次绑定，以及当前授权、锁定epoch、记录版本与库内提交/交付组合。提供方、实际调用方、错误顺序与失效恢复边界已核对，11项保护测试及身份guard变异红测提供对应行为证据。此状态不扩展为正式存储、独立认证可信根、平台保管、跨重启恢复、完整依赖安全准入、低配性能或M1整体验收。

## 成本与剩余门槛

本轮仍使用已有ring0.17.14和zeroize1.9.1，没有新增版本或本轮官方发布/维护/公告核查，不据此宣称完整依赖安全准入。自有Rust禁止unsafe；ring自身C/汇编及构建脚本边界保持。生产宿主不接入本实现，构建体积/摘要及依赖方向只证明产物身份与组合范围，不能证明供钥运行成本或低配性能。

Release宿主为1,808,688字节、SHA256 `44c104ba53d7dcfbcf26be9572785e05e3e48d606f3b61b3974d47ed722d5881`，事件程序为2,105,536字节、SHA256 `3a68049091203701a947b32af0885818574ee19b917a76f51b9d2613d2142433`，均与组件读取授权切片相同。事件驱动source摘要为 `b92efea7c6501d117443f9a428952cf80cf6d8efd994f31b6f369a9651193629`，worker基准为 `e38acf8f0924deddfc75b7a3e0d7464303fa07a24b696d7a3a86bc2425e06871`，各自文件集合不同且均覆盖新增owner文件；计算摘要未执行负载。

运行期增加的是固定owner身份及一次绑定检查，原钥/nonce/锁定epoch移动到单独对象，未重复生成或保存钥；实际RSS、CPU、延迟和低配设备尚未测量。未运行真实TCP/TLS、浏览器或standard/stress/soak，保持此前执行限制；历史worker超时和事件129.5ms失败继续开放。

lock保留内存钥，作用域结束也不声明ring内部钥、交换区或系统副本安全清除；已交付明文不可追溯收回。独立对象不等于独立认证可信根，也没有原始钥导入/导出、轮换、跨进程/跨重启恢复、持久确认、成熟磁盘格式、崩溃对账或真实租户隔离。本轮只推进独立内存供钥组合，F-04及M1整体仍未验收。
