# M1 内存记录保护与提交组合记录

日期：2026-11-03。本文记录Host绑定切片；最新供钥组合/检查/产物见 [独立供钥记录](key-owner.md)。状态：第一方内存实现，当前行为见受限Reviewed [契约v4](../../contracts/host/data-protection.md)，本报告Host绑定证据属于当时v3，选择见 [ADR-0012](../../decisions/0012-memory-protection.md)。本保护切片封住Store借另一Host同名插件授权重新发起读写的边界；仍为M1，进度单一维护于 [台账](../progress.md)。没有持久化或正式密钥保管接口，不能关闭F-04。

## 实现与所有权

| 模块 | 唯一职责与边界 |
| --- | --- |
| `crates/ekdys-core/src/host.rs` | Host及CallTicket共用不透明HostIdentity，Host::identity只提供进程内实例比较；沿用原checked原子分配，不保活Host、不授予权限或验证真实主体 |
| `crates/ekdys-protection/src/record_store.rs` | RecordStore绑定创建HostIdentity、KeyOwner身份、已安装plugin与固定record目标；该目标在构造时编码为唯一私有AAD，读写借用，唯一持有可选CommittedRecord，不持钥或锁定epoch。begin/finish均核对Host归属；CommittedRecord同时拥有版本与密文，无第二份可变当前版本；commit_write全部检查后直接替换，finish_read拒绝旧版本明文 |
| `crates/ekdys-protection/src/key_owner.rs` | KeyOwner独立持钥、进程身份、一次绑定及锁定epoch，所有Store操作显式借同owner；实际结果见独立供钥记录 |
| `crates/ekdys-protection/src/key.rs` | 唯一MemoryKey、系统随机原始密钥、标准AEAD、先消费的单调nonce及每钥预算；Zeroizing临时明文与认证失败缓冲。不管理记录提交、版本或授权，不提供钥导入/导出/复制 |
| `crates/ekdys-protection/src/record_store/tests.rs` | 真实Host与受信合成操作链；私有损坏/版本边界夹具，不为测试暴露生产密文安装或时钟接口 |

原KeyVault和返回ProtectedRecord的公共finish_write入口已删除。调用方只能持不透明Pending，不能把密文自行安装为当前值。当前开始顺序为输入边界（写入）→owner身份→lock→创建Host→Host授权；提交顺序为Store身份→owner身份→lock→owner epoch→创建Host→Host票据→revision→checked_add→一次替换，替换后直接返回成功；缺失先经Host绑定及授权检查。两个同版本写入最多一项提交，旧读在版本更新后拒绝；冲突、撤权、锁定、输入拒绝或丢弃不推进版本，也不自动重试。

此前Store只固定plugin字符串，另一Host可给同名插件签发新票据，因此原有跨Host旧票据拒绝不足以限制新操作。现在WrongHost在查询缺失或密码操作前拒绝新读写，最终完成也拒绝传错Host。lock/unlock不能重绑，原Host撤权不能借另一Host批准绕过；移动原Host仍能正常使用。动态授权仍由Host验证，实例标识不是租户/部署认证、权限凭据或跨进程隔离。

密钥不进入SDK、插件、日志、argv或目录。Store只持不保活Host/owner的身份值，仍只保留一个当前密文，没有旧版本历史、读缓存、线程、锁、轮询、注册表或后台任务；Pending数量由可信调用方限制。明文上限64KiB，nonce失败不回退，锁定/解锁不重置。版本耗尽在seal前拒绝，现存记录可读。lock不能收回已合法交付的明文，库内部钥展开/系统副本和真实主体/跨进程租户隔离不在本层保证内。

## 实际验证

该历史验证使用macOS ARM64开发机、Rust/Cargo 1.87.0，项目缓存与锁定离线依赖；没有运行低配设备、其他系统或真实账户。当前工具链见[升级记录](rust-toolchain.md)。

```sh
CARGO_HOME="$PWD/.cache/cargo" cargo test -p ekdys-protection --locked --offline
CARGO_HOME="$PWD/.cache/cargo" cargo test --workspace --locked --offline -- --skip net::tests
CARGO_HOME="$PWD/.cache/cargo" cargo clippy --workspace --all-targets --locked --offline -- -D warnings
```

Host绑定切片当时10项回归实际通过：8项组合真实Host和RecordStore，2项执行实际密码库nonce故障流程。Host绑定切片结果包含于`.cache/host-binding-rust.log`，代理定向绿测为`.cache/protection-host-binding-green.log`：

| 操作链 | 检查 |
| --- | --- |
| 未批准/锁定→拒绝→批准/启用→缺失→丢弃首候选→首写→上限拒绝→空内容/最大内容 | 缺失不泄漏给未授权者，缺失与空内容区分；真实提交才从0变1，拒绝不推进版本或消费nonce |
| 两个首写竞争→一项提交→旧候选冲突→正常读→两个编辑及旧读→一项提交→冲突→新操作 | 旧写不能覆盖，旧读不能交付；当前值/版本保留，丢弃编辑不使合法读取过期，新操作恢复 |
| 正常→读写在途→锁定→拒绝→解锁→旧epoch拒绝→新提交 | 原记录和版本保持，重复unlock幂等，nonce不回退；已交付明文不追溯收回 |
| 正常→旧读写→新提交→撤权/停用/重装→重新批准→完成旧结果 | Host失效优先于版本冲突，新票据可读取/更新当前值 |
| 正常→错钥/nonce或密文篡改/截断/超限/跨目标→拒绝→恢复 | 完整性失败不返回部分/空内容，不改当前密文或版本；私有夹具说明整旧密文仍可认证，不声称AEAD防回滚 |
| 正常→不同Store/Host完成→epoch穷尽→独立实例恢复 | 旧操作拒绝、无误提交，epoch穷尽保持锁定 |
| 两个Host同名同授权→空/非空跨Host begin与finish→原Host撤权→另一Host重试→锁/解锁→原Host重新批准/移动→新操作 | wrong_host拒绝、lock优先；不泄漏缺失或消费nonce，原数据/版本保持，新合法操作及另一Host独立Store可用 |
| 正常→最后记录版本提交→旧结果冲突→重复新写拒绝→锁/解锁→正常旧读 | 版本不回绕，已有内容可读；私有nonce探针证明耗尽拒绝在seal之前 |
| seal失败→后续成功；最后nonce→反复耗尽→旧读→新key | nonce先消费且不回绕，新key不能互解旧key记录 |

本轮先仅增加双Host流程，用is_err断言运行原生产实现，实际退出101：“another Host must not prepare this Store's first write”，日志`.cache/protection-host-binding-red.log`。加入绑定后断言收紧为WrongHost，整个crate10项通过。补充 nonce 观测后，最终 workspace 检查通过。修复前后使用同一公开Store API，没有兼容分支。前轮版本防线的独立变异红绿仍为历史证据，见`.cache/record-commit-validation.json`。

Host绑定切片当时workspace非网络Rust **141项通过**，18项net过滤、1项独立性能忽略；格式、全targets Clippy `-D warnings`、61份Markdown与锁定离线workspace Release构建通过。日志为`.cache/host-binding-rust.log`、`host-binding-format.log`、`host-binding-clippy.log`、`host-binding-docs.log`、`host-binding-release.log`，结构结果为`.cache/host-binding-validation.json`。SDK/Web和Python工具未改，本轮未重跑；前轮48项SDK/Web逻辑证据仍属前轮。

Host绑定切片的保护验证及受影响core、两crate清单、根Cargo.toml/Cargo.lock按路径排序、路径及内容各以NUL分隔的SHA256为`b14eee1b3dbd778aec2518ad16bd5ea498863fef3316706bfb5232a7130e728f`。事件驱动与worker基准各自函数得到的全树摘要分别为`9ac174729e24562b244954ca2414bd1359e50b1b08448546a987866957e28a4c`、`e4a9def0e2ef3ad736d5585b0a88588f16fd38bf4ce1c685141952f4bef70373`；三者文件集合不同，没有运行负载。该切片宿主Release为1,791,504字节、SHA256 `80b84042766f8c28498f21c6ea70bd61a1d823db1aa765c0b93c6f4dee67aa49`，事件Release为2,088,720字节、SHA256 `05d8e32c1ce2163e49b3712d2e655fcf62808e08c1a60009e4904eac77086d07`；与前轮产物一致。当时cargo tree确认两个宿主均未引入独立保护模块，日志`.cache/host-binding-dependencies.log`。大小/摘要不证明新验证运行成本或低配设备通过。

## 审查与依赖

新增保护测试验证了 HostIdentity 与 Store 的绑定。补充 nonce 观测后，工作区回归通过。代码复核覆盖core/Store、契约v3与本地HostIdentity增量：未发现必要缺陷，确认类型不可外部构造/序列化、标识不保活/不授权、原票据/TTL校验保持、begin/finish均绑定创建Host、提交权威不变；未建议新增抽象。代理为同一协作任务，不是独立安全审计。本地插件契约整体沿E-CONTRACT-01受限Reviewed，本轮增量单独复核，不把此前静态审查冒充当前运行证据。

本轮不新增第三方依赖。官方来源要求已同步 [技术政策](../technology-policy.md)、协作约定及变更/ADR模板：核对官网/上游仓库归属，版本/支持/接口语义分别使用对应维护者的一手资料；第三方汇总只作线索。ring 0.17.14与zeroize 1.9.1沿同日此前限定核对结果，没有在Host绑定切片重新完成全依赖审计：ring [维护者发布记录](https://github.com/briansmith/ring/blob/main/RELEASES.md) 0.17.14为2025-03-11、0.17.15仍TBD；辅助RustSec记录[2025-0007](https://rustsec.org/advisories/RUSTSEC-2025-0007.html) 已撤回，[0009](https://rustsec.org/advisories/RUSTSEC-2025-0009.html) 修复范围≥0.17.12，[0010](https://rustsec.org/advisories/RUSTSEC-2025-0010.html) 未维护范围是0.17之前。许可证ring为Apache-2.0 AND ISC；zeroize为Apache-2.0 OR MIT、MSRV1.85。本地zeroize Vec实现覆盖spare capacity，不推导密码库内部钥或系统副本全部清除。产品准入前须补齐官方修复/维护及全部直接/间接依赖依据，不能从这些局部记录宣称无高危漏洞。

## 持久化候选研究与下一步

2026-11-04的12项官方资料重新读取及原始摘要见`.cache/reopened-validation/official-results.json`，该次为候选研究，没有构建。2026-11-05已按[工具链记录](rust-toolchain.md)升级至Rust1.99.1，并从官方SQLCipher4.20.0源码构建CommonCrypto内核，以rusqlite0.41.1非bundled `sqlcipher`及实际锁定的libsqlite3-sys0.39.1完成构建/链接、WAL检查、跨进程重新打开和拒绝后恢复，见[存储适配记录](storage.md)与E-STORAGE-NATIVE-01。这关闭本机原生适配前置项；独立供钥/恢复、正式保护语义及RF-02最小组合仍开放。公开安全公告空列表不构成无高危或LTS证明。

下表区分已取得的原生验证与尚未采用的候选，不把独立验证程序当作产品存储：

| 候选 | 具体依据与当前决定 |
| --- | --- |
| age格式的Rust实现rage/age | [Rust实现上游README](https://github.com/str4d/rage/blob/v0.12.1/README.md) 明确自己是age的Rust实现，链接独立[格式规范](https://age-encryption.org/v1)及设计方；不能把Rust实现发布等同格式维护方发布。上游latest API实际返回非预发布[v0.12.1](https://github.com/str4d/rage/releases/tag/v0.12.1)，2026-07-14发布，含armor严格解析与async截断挂起修复；[固定标签crate清单](https://github.com/str4d/rage/blob/v0.12.1/age/Cargo.toml) 仍标BETA/experimental，包含HPKE/P-256/ML-KEM等依赖。没有据此称LTS或完成安全准入。X25519公钥接收者不能单独证明写来源；[上游protocol源码](https://github.com/str4d/rage/blob/v0.12.1/age/src/protocol.rs) 的with_user_passphrase明确面向人类口令并推荐程序化加密使用x25519，对称模式还需派生成本/适用性证据，不为绕过来源认证而直接采用。辅助[RustSec记录2024-0433](https://github.com/RustSec/advisory-db/blob/main/crates/age/RUSTSEC-2024-0433.md) 指向上游修复提交，当前0.12.1处于其patched范围，仅证明这一条记录不影响，不代表全依赖无漏洞 |
| SQLCipher内核 | [Zetetic官网Community页](https://www.zetetic.net/sqlcipher/community/) 明确“our git repository”指向sqlcipher/sqlcipher，确认发行方与仓库归属；Community只有论坛支持，不提供private support，不由此推导LTS或固定维护年限。官方[v4.20.0](https://github.com/sqlcipher/sqlcipher/releases/tag/v4.20.0) 于2026-10-27发布，SQLite基线3.54.1，修复cipher_migrate较早失败延迟报告；BSD三条款许可证。前一[v4.19.0](https://github.com/sqlcipher/sqlcipher/releases/tag/v4.19.0) 说明sqlcipher_export及hexkey两项low-risk问题并建议升级。本轮已从官方4.20.0源码实际构建并运行，身份为4.20.0 community/3.54.1/commoncrypto；不推导完整SQLite/密码后端安全审计结论 |
| rusqlite封装与实际内核 | 独立Rust封装上游[最新稳定v0.41.1](https://github.com/rusqlite/rusqlite/releases/tag/v0.41.1) 于2026-10-28发布；[固定README](https://github.com/rusqlite/rusqlite/blob/v0.41.1/README.md) 与发布包互相指向该维护者仓库。[标签根清单](https://github.com/rusqlite/rusqlite/blob/v0.41.1/Cargo.toml) 为MIT/MSRV1.89，其[sys标签清单](https://github.com/rusqlite/rusqlite/blob/v0.41.1/libsqlite3-sys/Cargo.toml) 为0.39.0/MIT/MSRV1.88，bundled-sqlcipher精确依赖sqlcipher-src=419.0.6。标签清单与发布解析分开：本轮从crates.io取得并经Cargo锁文件校验的实际组合为rusqlite0.41.1/libsqlite3-sys0.39.1，仅启非bundled sqlcipher，显式链接官方4.20.0/CommonCrypto原生prefix，不含sqlcipher-src或本地patch。独立工具锁文件保存在tools/storage-check，生产锁文件未改；Rust1.99.1满足最低要求。未使用全局缓存中的旧封装或旧内核 |
| sqlcipher-src源包装 | 该独立包装的维护者仓库为LucaCappelletti94/sqlcipher-src，不是Zetetic官方发行；419.0.6的[作者发布包说明](https://docs.rs/crate/sqlcipher-src/419.0.6) 标为SQLCipher4.19.0/SQLite3.53.4/LibTomCrypt1.18.2。[420.0.0标签清单](https://github.com/LucaCappelletti94/sqlcipher-src/blob/v420.0.0/Cargo.toml) 说明SQLCipher4.20.0/SQLite3.54.1/LibTomCrypt1.18.2、MSRV1.81、许可证MIT AND BSD-3-Clause AND blessing AND WTFPL，[发布记录](https://github.com/LucaCappelletti94/sqlcipher-src/releases/tag/v420.0.0) 为2026-10-30。这里只是包装作者内容声明，尚未下载amalgamation、核对来源哈希、确认密码后端维护/安全或运行内核版本；不能视为Zetetic对包装背书。rusqlite固定精确419依赖，给应用另加直接420依赖不能替换其实际链接内核，不以双版本或本地patch伪装升级 |

age原始元数据、固定清单、README及辅助公告分别保存在`.cache/age-latest-release.json`、`age-0.12.1-Cargo.toml`、`rage-0.12.1-README.md`、`age-RUSTSEC-2024-0433.md`；age仍未采用。此前crates.io API的HTTP403与猜测SECURITY.md路径的404仅代表对应请求；本轮官方源下载、实际Cargo包获取与构建均成功，不能继续视为当前适配阻塞。SQLCipher公开GitHub安全公告空列表不证明没有漏洞或无安全维护；完整支持周期、直接/间接依赖、SQLite及密码后端安全核查未完成。

下一步在已通过的原生适配前提上，收敛正式独立供钥/认证、数据及授权上下文绑定、恢复/轮换与目标隔离的最小组合，不以工具的固定合成上下文替代真实主体。创建与打开分开，错钥/失钥/损坏不能初始化或覆盖，打开先认证既有数据与对象上下文；本轮已在工具验证相应拒绝和原数据不变，但尚未接入业务。所有落点/派生物、持久确认、备份恢复及撤销对账继续按成熟方案取证。若涉及文件替换，须明确单owner、临时密文create_new/finish/sync、最终授权、rename及目录同步；rename后同步失败是提交未知，清理失败可见。数据库的WAL/日志/临时落点与事务验证不代替崩溃、断电或NAS网络文件系统语义证明。

当前内存记录提交没有文件落点、断电/崩溃、跨进程供钥、轮换/备份恢复或权限对账资格。真实 TLS／浏览器与负载已恢复执行，范围与结果以[进度](../progress.md)为准；历史worker超时和事件p99失败继续开放。不以有界结构、构建或功能通过宣称低配性能验收。
