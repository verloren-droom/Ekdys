# M1 加密存储适配验证

更新：2026-11-05。当前Host×SQLCipher授权、生命周期失效、WAL维护及事务故障已有受限组合证据；本轮数据库外独立恢复根保护原数据钥的有限封套已完成真实原生旅程：原DEK清空后，两个新进程仅用独立恢复凭据与封套打开原库，并沿唯一授权旅程完成未批拒绝、明确批准及真实新事务。平台供钥成功组合列为待验；本轮有限恢复实证不代替正式恢复身份、外部保管与新鲜度或产品持久化；本机参考范围的RF-02/RF-03结论见[收尾核对](closeout.md)。

## 独立恢复根与认证钥封套

本轮依[独立恢复的有限契约](../../contracts/host/encrypted-storage.md#独立恢复的有限边界)推进RF-02：受信控制owner分别生成独立32字节高熵恢复根与SQLCipher原始数据钥，不以口令、业务数据、原数据钥或被锁数据库自证恢复权限。恢复根、外部预期store_id及当前epoch由数据库外owner持有，仅经匿名stdin管道交受信Rust工具；不进入明文文件、argv、环境、SQL日志或报告。控制器为每个seal尝试分配新根，一根只封装一次，失败同样销毁不重试；这一约束由控制器跨进程执行，单次 Rust 命令仅处理本次封装。原数据钥在正常旧库操作、封装及检查后由控制器实际覆盖并清空，再启动只接受独立恢复凭据与封套的新进程，本轮真实结果及身份见下文。

实现位于独立工具私有`src/recovery.rs`，不加入生产workspace、事件服务或KeyOwner，也没有Provider/注册框架或另一份Store。复用根已锁定的ring0.17.14，AES-256-GCM与完整128位tag保护32字节数据钥，系统随机96位nonce。固定封套为68字节：8字节`EKDYSRK1`头、12字节nonce、32字节数据钥密文、16字节tag。AAD严格为`Ekdys storage recovery key`＋NUL、固定头、固定`dev.ekdys.storage`、外部预期16字节目标和8字节大端非零epoch；前缀固定、其余定长，无可变拼接歧义，不从封套、路径或数据库寻找目标/epoch，不尝试多个根或旧格式。格式标识不迭代自有0.1.0版本。

| 唯一内部入口 | 输入、结果与失败边界 |
| --- | --- |
| `seal-recovery ENVELOPE_PATH` | stdin依次为恢复根32B、原数据钥32B、目标16B、epoch8B、EOF；完整argv/输入/尾随与epoch先校验。只exclusive新建0600文件，不替换旧封套，写入及sync成功后仅输出`recovery_sealed`；失败部分文件保留给控制owner清理，不打开数据库。 |
| `recover DB_PATH ENVELOPE_PATH` | stdin仅为恢复根32B、目标16B、epoch8B、EOF，无原数据钥槽。以NOFOLLOW/NONBLOCK打开实际regular/private封套，最多读69B，严格要求68B及固定头；完整AEAD认证成功后才打开既有库，输出原`authorized_verified`。缺/错根、错目标/epoch、篡改、缺失或损坏的恢复凭据或封套均不改走初始化、换钥或其他供钥来源。 |

错误顺序和静态码与契约一致：缺短根/钥/目标/epoch分别使用`storage_recovery_root_input`、`storage_recovery_key_input`、`storage_recovery_context_input`、`storage_recovery_epoch_input`；尾随优先`storage_input_trailing`，完整零epoch为`storage_recovery_epoch_invalid`。文件取得/读写/sync或类型/私有权限失败为`storage_recovery_file_failed`，长度/固定头错误为`storage_recovery_format_invalid`，错误恢复凭据与封套与认证拒绝统一`storage_recovery_integrity_failed`，系统随机失败为`storage_recovery_random_failed`。文件权限检查不覆盖owner/ACL、祖先链接及全部同用户竞态；文件sync不等于父目录条目耐久，文件I/O也无硬实时保证。

认证只取回原DEK，不产生批准。恢复后直接调用原`authorization_journey::run`：创建默认无批准的Host、真实拒绝读写、分别明确批准、复核旧票据与生命周期失效、提交真实事务并核对精确版本递增，最终恢复合成标记并明确关闭；再新Host重开时仍先拒绝读写，读批准后只允许读，写保持拒绝。封套不保存CallTicket、会话或批准，不恢复旧候选；读取交付/事务COMMIT前的当前Host复核与关闭错误优先级沿唯一原路径。控制器复用原Child所有者和输出/期限预算，独占进程组、管道及临时文件收尾，不增加恢复旁路。

Rust helper自有恢复根、原DEK、恢复DEK及解密临时缓冲使用Zeroizing；ring展开钥、SQLCipher、Python/OS内部副本不承诺全部清零。外部目标和epoch是独立受信输入，epoch绑定不证明新鲜；同时回滚外部来源，或同epoch内回滚业务库，本切片不能检测。正式恢复管理员身份、根离线保管/泄露撤销、轮换/重新封装、持久授权与备份当前权限对账仍由M2承接；现代Keychain成功供钥仍待验收。

2026-11-05实际核实[ring官方仓库](https://github.com/briansmith/ring)、[发布记录](https://github.com/briansmith/ring/blob/main/RELEASES.md)、[维护/安全政策](https://github.com/briansmith/ring/blob/main/SECURITY.md)及其[crates.io登记](https://crates.io/crates/ring/0.17.14)：当时最新稳定为未撤回的0.17.14，发布包校验值与原根锁一致；维护者只承诺支持最新release，没有LTS承诺，许可证为Apache-2.0 AND ISC。官方公开advisories查询为空不证明无漏洞，README对侧信道、工具链/目标支持及保证的限制保持。本轮一手响应、URL/UTC/SHA和锁定包AEAD/nonce/SystemRandom源码见`.cache/m1-recovery-closeout/official/`，不是独立安全审计或全部依赖长期安全资格。

独立Cargo清单只增加根已使用的精确ring0.17.14与无默认特性的nix0.31.3，后者只提供Unix打开标志；原22项锁包版本保留，新增21项版本/checksum均已存在于根锁。首次默认Cargo缓存离线生成因缺精确rusqlite失败，随后使用原准备入口的仓库`.cache/cargo`离线完成，没有下载、回退旧版本或扩大生产依赖。修改、精确命令、合并输出与只读审查见`.cache/m1-recovery-closeout/rust-review.json`；fmt及严格all-targets Clippy的执行记录与实际原生旅程分别记账，不以静态检查代替运行证据。

### 本轮独立恢复的实际结果

2026-11-05 执行一次 `python3 -B -m scripts.checks.sqlcipher --sqlcipher-prefix SQLCIPHER_PREFIX`，使用原仓库缓存和官方CommonCrypto原生库，经原准备入口定包重建后完成18个顶层旅程组。完整命令退出0、6.181秒，未超时、无退出后存活后代，报告`passed=true`及`temporary_materials_removed=true`；这些组包含嵌套故障和恢复，不是18个独立业务场景，也不是恢复性能基准。执行命令、源码/产物、外部预算与清理记录见`.cache/m1-recovery-closeout/storage-initial.json`，原始JSON报告为`storage-initial.log`。

| 真实旅程 | 实际结果 |
| --- | --- |
| 原库正常→封装→销毁原DEK | 原库创建、原钥正常打开与seal分别在不同进程完成；封套严格68B，控制器在所有recover前实际覆盖并清空原DEK，报告`original_dek_cleared_before_recover=true`，此后不保留原钥输入槽或供钥回退。 |
| 恢复凭据或封套缺失/截短/错误/篡改及异常文件→拒绝保态 | 独立恢复组35项拒绝均取得预期静态码，包括两模式的短字段、零epoch/尾随、错根/目标/epoch、头/长度、nonce/密文/tag改变、目标封套交换、已有封套禁止覆盖、缺失/最终链接/FIFO/非私有封套；拒绝前后原库及封套摘要保持。 |
| 认证前拒绝与真实打开否定对照 | 错根＋不存在的数据库仍为`storage_recovery_integrity_failed`；正确恢复凭据与封套＋不存在的数据库为`storage_open_failed`且未创建空库，区分完整认证与后续打开。 |
| 仅独立恢复凭据与封套→当前Host恢复→再次新进程 | 两个新进程均输出`authorized_verified`，与原库创建、原钥正常打开及seal进程身份不同；真实执行原fresh Host未批读写拒绝、分项批准、事务/精确版本及生命周期旅程，恢复原标记并关闭，再fresh Host重开仍不恢复旧批准。 |
| 加密落点、输出及收尾 | 实际文件和编码报告通过具体raw/hex秘密与合成记录扫描；销毁的原DEK只保留不可逆扫描身份。封套在拒绝和两次正确恢复后摘要保持，正常临时文件清理完成；不声称扫描覆盖全部泄露类型或全部运行期副本。 |

两个恢复进程分别为44120、44121，原创建44081、正常open44082、seal44083，记录仅用于本次身份取证，不是运行路径或固定进程假设。原生引擎均为SQLCipher4.20.0/CommonCrypto/SQLite3.54.1；实际工具SHA256为`fc9b92ebb26a06d71cd351eccd3a2463ba517c7ccb557b9f3a19a0d769cfe693`，控制器为`e695ae314d75a11263e59f2c54b1d397a72984f927758f38bfa9eb5f525c37da`，原生库/头文件及各模块身份保留在原报告。68B封套摘要为`db1097003e386f092c4f2f08544eedeb7110f14a70f776dadb6f35e6f5177cfa`，两个恢复旅程最终关闭库77,824B，不据文件体积推断容量或加密成本。

复核覆盖官方密码 API、私有 Rust 模块的资源所有权及控制器实际调用。此次关闭的是本机受信外部root/目标/epoch前提下的有限独立恢复机制实证；正式外部保管、身份/epoch新鲜度、权限账本与备份对账、Keychain成功供钥及完整产品恢复继续待验收。根随后执行的完整M1检查77.999秒通过，实际命令/结果见`.cache/m1-recovery-closeout/m1-final.{json,log}`及[进度](../progress.md)，整体收尾仍按[出口核对](closeout.md)判断，不由本次原生或功能通过代替里程碑验收。

## 生命周期失效与构建产物身份

本轮把契约已有的停用/重装要求与真实SQLCipher连接组合：已批准并读取正常值，保留已解密读取或真实未提交写候选，停用再启用后旧候选必须stale_ticket；同ID卸载重装后，无论先消费旧候选还是先重新批准，旧读都不交付、旧写都显式回滚。新安装没有旧批准，未批准新读写为permission_denied。每次拒绝后用原Store新票据读取原值，再以实际COMMIT精确previous+1验证失败候选未消耗版本；最终继续原明确关闭、新Host及新进程重新批准流程。

`authorization_journey`只抽取唯一manifest构造供首次安装与重装共用，生命周期旅程放私有子模块；不增加连接/版本旁路、时钟操控、线程或生产hook。正常代次和事务防线原本已存在，本轮闭合其数据库组合实证，不声称修复旧授权绕过。

构建准备则修复了已复现的验证可靠性问题：同名缓存包使用共享target构建后，旧prepare_storage可把正式包判fresh，但顶层执行文件仍是缓存副本，并将其与当前正式源码一起记入报告。本轮真实对照先构建正式包，再实际构建同名缓存包；旧函数返回缓存二进制摘要，原生故障旅程确实执行了该错误副本。新函数只clean独立工具的dev包，再locked/offline构建，保留依赖；清理失败不继续，清理与构建共享原180秒预算，构建和收尾成功后仍复核总截止。报告保留两阶段输出摘要，不记录秘密或原始构建输出。

纠正后的真实产物身份对照及17组完整原生旅程通过，含两个实际授权进程进入新增六条生命周期候选旅程、WAL/事务失败/崩溃恢复及具体字节扫描和清理。10项Python存储工具回归通过，其中新两项含真实清理非零、到期、输出超预算→不构建/不把旧文件计通过→新准备恢复，以及受控时钟下两个阶段共用期限/子阶段成功但总期限耗尽仍拒绝。首测试的三处失败只因macOS临时目录别名断言，修正夹具resolve后通过，旧源码和记录保留。首次手动覆盖文件的取证尝试没有复现同名包机制，明确不计红；后续实际构建另一个同名包的对照才成立，未覆盖该失败记录。

本轮fmt/严格all-targets Clippy及使用同一准备入口的6项供钥控制器合成回归通过，后者只使用内存/管道夹具，不调用系统Keychain。构建/故障旅程和最终源码、原生库、实际二进制/报告摘要汇总于`.cache/storage-lifecycle/validation.json`。验证覆盖控制器修复、生命周期及工具故障回归。原Store读写路径未变，未重跑浏览器或声称速度改善；自然TTL/维护跨TTL、真实checkpoint或COMMIT文件I/O、ROLLBACK/close故障仍未联合注入。定包重建不证明抵御受信构建/执行期间的并发源码或产物替换。

## 复用连接的写前WAL维护

本轮审查发现，原生create为保留提交后、checkpoint前崩溃点而设置`wal_autocheckpoint=0`；私有Store复用该配置，连续更新小记录仍会积累加密WAL。64KiB记录预算不能替代日志维护。改动只在参考适配器，不把数据库加入事件服务/通用核心，也不改原create、保护配置、同步级别或崩溃旅程。

Store在开始授权之后、IMMEDIATE事务之前，沿同一已认证连接执行`main.wal_checkpoint(NOOP)`取得帧数，达到256帧才执行TRUNCATE；只接受`(0,0,0)`。维护可能等待，返回后再复核原票据才准备候选，COMMIT前的最终授权保持。busy明确拒绝本次新写而保留连接，释放竞争资源后需显式发起新操作；SQL错误及异常计数退役连接。没有自动重试、路径副本、辅助线程或每次强制checkpoint，也不在COMMIT后新增会把本次成功提交误报成失败的维护。阈值是维护触发线，允许一笔有界记录事务越线，不是文件硬配额、外部并发写入协调或产品数据库验收。

依据固定官方SQLCipher源码和安装头文件：autocheckpoint在COMMIT后用PASSIVE，默认hook忽略checkpoint返回值；journal_size_limit只影响日志重新使用时的截断，二者都不能冒充硬配额。NOOP从同一连接观察wal-index，不回填页、不取得checkpoint/write锁；仍有SQL与读取成本。本轮复用此前核验的4.20.0源码，未声称重新联网检查上游发布或安全公告。

真实旅程使用同一Store完成两次累积/维护/继续写入，再由第二个真实连接BEGIN并实际读取以固定旧快照；主连接推进至阈值后，TRUNCATE忙使下一候选明确拒绝，autocommit、原值和版本保持。释放reader后，原连接维护成功并提交64KiB新值，版本只递增一次，再恢复原标记、显式关闭、新Host重开重批并继续写入。额外切换为DELETE日志模式，验证NOOP负计数必须拒绝、退役原连接、保持版本，再明确重开恢复；没有把负计数静默当作零帧。

最终17组原生控制器通过，包含新WAL旅程及原目标/撤权/SQLITE_FULL/COMMIT未知/post-COMMIT SIGKILL恢复，临时文件已清理。缓存旧适配器运行新旅程实际返回`storage_failure_check_failed`，验证缺少维护能被检出；这是缓存否定对照，不是旧产品故障。源码、原生库/头文件、实际二进制、失败与修正记录汇总于`.cache/worker-exit/validation.json`。维护成功后等待跨过票据TTL，以及checkpoint I/O错误尚未直接故障注入，不把源码防线写成这些联合场景已实测。

验证中曾将同名缓存红测工具构建到参考工具的共享target；Cargo随后把正式包判为fresh，路径中的可执行文件却仍是红测副本，导致一次完整控制器失败。已用二进制摘要确认并保留该次结果，只清理独立工具包的可重建构建产物后重建，正式源码与实际执行文件身份匹配后通过。缓存对照使用隔离target，不把错误产物的结果算成实现回归或性能比较。

有限Release对照固定8批B/C/C/B/B/C/C/B，每批320次顺序更新，每16次提交64KiB、其余提交小记录；两组各1280次。基线/候选的实际WAL峰值为4,049,992/1,116,552B，写入p50为92/101µs、p99为1073/1448µs、max为2858/2875µs；新增维护有成本，不称零损耗。计时只含begin_write至COMMIT，版本检查/stat在计时外；整个loop墙钟为251,520/286,722µs、各批子进程CPU合计为0.257654/0.275230秒，口径不同不能相除当产品CPU占用。2560次版本/最终值、持有与关闭后的具体秘密及标记字节扫描、显式关闭/临时清理均通过。首组因共享target取得相同B/C二进制，已明确标无效；修正后隔离target且构建后先验证二进制不同，只执行一次完整对照。有效源码/构建/原始数据见`.cache/worker-exit/storage-compare/corrected/result.json`及`validation.json`，不外推浏览器、并发饱和或低配资格。

## 范围与职责

`tools/storage-check`为独立Rust验证程序，`scripts/checks/sqlcipher.py`拥有构建、合成密钥、临时目录、子进程和最终清理。工具单独锁定依赖与原生链接输入，不加入空宿主、事件服务或内存保护模块的依赖。根workspace显式排除该独立工具，常规检查不要求机器已安装SQLCipher。

沿用E-STORAGE-NATIVE-01从SQLCipher官方v4.20.0源码构建并核验的SQLite3.54.1/CommonCrypto原生库；独立工具使用rusqlite0.41.1的非bundled `sqlcipher` 特性，锁定libsqlite3-sys0.39.1，静态链接原库及系统Security/CoreFoundation，不引入sqlcipher-src或bundled-sqlcipher，不修改第三方源码。工具运行期严格核对三个引擎身份，拒绝普通SQLite、旧SQLCipher或其他密码提供方。原生构建与最终链接证据保存在`.cache/storage-native/`；其他平台/后端另行取证。最新稳定版本与局部验证不构成完整漏洞审计或长期支持承诺。

本轮保持[内存保护契约](../../contracts/host/data-protection.md)与KeyOwner原边界，不导出内存钥或将私有密文序列化到磁盘。合成钥仅由工具控制进程在内存持有，通过本地stdin管道提供给独立子进程；不进入参数、环境、日志或密钥文件。控制进程在生成钥前禁用core转储，子进程继承；Rust输入缓冲和raw-hex临时缓冲使用zeroize，Python持有的两份可变钥在finally覆写。不保证SQL/密码库、控制语言或操作系统内部的全部副本清零，也未验证swap、休眠、系统转储或被攻陷的授权进程。

SQLCipher4的默认页保护为AES-256-CBC和HMAC-SHA512。本轮输入为32字节随机原始密钥，通过SQLCipher规定的raw-hex方式设置；不能把它描述成人类口令经过默认口令KDF。运行期另要求HMAC开启、HMAC_SHA512及cipher_memory_security开启；原生编译固定TEMP_STORE=3、禁用扩展加载与SQLCipher内部日志。数据库内容及WAL页受SQLCipher保护，SHM仍含协调元数据；文件大小、文件名、盐和部分格式头等信息不承诺隐藏。

## 验证程序行为

原有命令为`storage-check create DATABASE`、`storage-check open DATABASE`、`storage-check authorized DATABASE`及`storage-check failures DATABASE`，只处理固定合成记录。这四种操作从stdin依次接收32字节钥和16字节预期存储目标，open/authorized/failures随后要求EOF；缺失或截断目标在打开文件前明确拒绝，不保留旧的仅供钥格式。本轮两种恢复命令按[独立布局](#独立恢复根与认证钥封套)显式分派，不改变原有四种模式。预期目标由控制owner独立生成和保有，不从待打开数据库、路径或输出推导；创建时与固定格式domain一起存入加密上下文，打开时必须匹配。相同钥下目标A/B的两份合法库不可互换；这只验证目标绑定机制，不是主体认证、租户隔离或持久授权。目标与钥均不进入参数、环境和报告。

create用独占创建取得全新空文件后以SQLite只打开既有文件的方式初始化；open从不使用CREATE，缺失、错误钥、损坏或上下文不符必须拒绝，不能改走初始化。

连接以SQLITE_OPEN_READ_WRITE/NO_MUTEX/NOFOLLOW打开，设置钥是首个数据库操作；随后先读取schema认证已有文件，再查询SQLCipher/SQLite/密码提供方及保护配置，避免版本查询掩盖错钥。新建使用WAL、FULL同步和内存临时存储，写事务提交后输出一条有界`wal_ready` JSON并等待控制进程检查派生文件；收到单字节`c`及EOF后显式checkpoint与close，成功输出`closed`。open执行完整性/上下文/记录的校验读取，显式close后输出`verified`及非秘密的引擎身份；连接标志并非SQLite READ_ONLY，文件集合不变由本轮实际摘要验证。错误只输出静态类别，不输出钥、记录、路径或底层SQL异常。

控制进程保持原字节与进程期限预算，任何子进程、管道、数据库close或清理失败都使验证失败。JSON标记仅是验证工具的控制协议，不是产品SDK、授权或持久ACK；受信预期目标与固定格式domain的组合不构成真实部署/租户身份。

### 提交后进程崩溃的验证边界

此前补充的旅程在`wal_ready`后检查真实非空WAL及加密落点，不发送关闭确认，显式SIGKILL仍存活的直接子进程，并要求观察该信号退出、两路EOF且没有`closed`。Child仍唯一拥有进程组、管道和最终回收，不能把兜底close自动杀进程记为成功的崩溃注入。随后由新进程以原钥和独立预期目标打开实际DB/WAL，通过引擎身份、SQLCipher/SQLite完整性及合成记录校验；正常关闭后再次新进程校验，检查所有实际派生文件的具体泄露字节及清理终态。

该旅程只验证此COMMIT后、checkpoint前故障点的进程崩溃恢复。WAL恢复与checkpoint允许合法改变DB及派生文件集合，不使用普通拒绝分支的全文件摘要不变断言；已关闭数据库的错钥、错目标及损坏拒绝仍要求原集合不变。控制owner持续保有原钥，不称失钥恢复、断电、任意crash点、正式持久ACK或产品存储完成。

## 已完成的实际旅程

- 新建、事务写入及保持未checkpoint的真实WAL；DB为4096字节、WAL为12392字节、SHM为32768字节。持有阶段及关闭后的整个文件集合均检查固定合成记录/上下文、原始钥和hex钥未出现，DB不含普通SQLite明文头；扫描只验证这些具体字节没有泄露。
- 显式关闭后，以新进程和原钥重新打开并验证记录与完整性。
- 缺钥、短钥、错钥、缺失数据库、重复创建及损坏/截断副本明确拒绝；错误打开不得修改既有数据集合或创建空库。
- 原钥新进程恢复到原数据；子进程、管道和临时文件全部回收，检查清理终态。

`E-STORAGE-NATIVE-01`原适配轮最终关闭DB为12288字节；完整性及内容验证通过，拒绝、重新打开和恢复之后的原文件集合SHA256不变，损坏/截断副本在拒绝后也保持原样。上述10阶段最终旅程退出0，报告`passed=true`、`temporary_materials_removed=true`，见`.cache/storage-native/native-journey-final-verified.log`；原生工具格式与全targets Clippy `-D warnings`通过。创建文件、WAL、close或清理任一阶段失败均拒绝，不能凭数据库写入完成或进程退出0单独判定成功。验证发现的NOFOLLOW与macOS临时目录别名、错钥认证顺序和PRAGMA返回类型问题已修正，初始日志记录了这些开发阶段的失败，旧产品缺陷未在该次测试中复现。

原适配轮的集成检查为229项Rust功能＋1doc、54项SDK/Web、62项Python及四个TS/JS CLI探针通过；16项真实Rust网络测试、8项真实Python网络测试明确排除，5项原设计忽略保持。初次非网络包装执行在受限killpg/ps及缓存包装导入处失败，修正后分别执行并记录，不把首次包装写成通过。该轮完整check_m1的执行请求被拒绝，没有重跑真实TLS/浏览器或性能；其他轮次完整验证保持各自身份。证据汇总见[进度](../progress.md)。

### 此前受信目标与提交后崩溃的结果

`E-STORAGE-CONTEXT-01`在同一官方原生库/头文件及独立锁文件下实际构建新Rust工具，最终有界旅程退出0，`passed=true`、临时文件已清理。共15个顶层旅程组（包含嵌套拒绝/恢复），不是15个独立业务用例或产品容量；报告不足8KiB、仍受32KiB限制：

- 同钥的A/B均正常创建，互换预期目标双向返回`storage_context_failed`，原关闭文件集合及摘要不变；各用正确目标的新进程读取恢复。缺/短钥与缺/短目标分别拒绝，create不产生文件，open不改原数据；旧仅钥输入无兼容回退。
- 独立目标C在`wal_ready`时DB4096B、WAL12392B、SHM32768B；未发送关闭确认，真实直接child以`-9`退出且双管道EOF、无`closed`/stderr。崩溃后WAL仍存在；DB-only副本因缺少上下文拒绝，原崩溃集合未被对照操作改变。
- 随后原钥/预期目标在新进程通过引擎身份、双完整性与记录校验；close后DB12288B，再次新进程读取成功。三次创建与恢复的引擎身份相同。只证明恢复后新读取，不称新写已验证。
- 对实际DB/WAL/SHM、损坏副本及DB-only对照扫描固定记录/domain、原钥及全部目标的raw/hex具体字节；报告编码后也检查钥与目标未进入报告。扫描不是全类型泄露审计，恢复不引入明文文件或自动初始化。

此前`E-STORAGE-CONTEXT-01`当轮独立工具fmt及严格all-targets Clippy通过，Python源码语法检查通过。控制器8项真实管道回归首跑失败：2个测试方法中的3个子项/错误被沙盒`killpg`权限阻断，日志还保留原输出超量/期限故障及ResourceWarning；随后同命令的沙盒外执行申请返回`Rejected("rejected by user")`，未启动重跑。随后修正测试夹具的原子屏障和检查顺序，当轮最终测试源码仅静态检查，首跑日志绑定原源码，不能声称8/8或完整故障清理资格。实际SQLCipher旅程、静态检查与当时未完成的控制器回归分别记账；该轮不改变生产workspace、依赖/版本或网络通路，未重跑TLS、浏览器、Release或性能。原生旅程源码、二进制、原生库和日志摘要、基线/补丁与限制保存在`.cache/storage-recovery/validation.json`，审批拒绝另存`controller-tests-denied.json`。当前实际重新执行、修复和8项通过见下一节，旧记录不改写为新结果。

## 崩溃校验失败时的直接子进程回收

2026-11-05，执行申请获准后，实际运行此前未执行的最终 8 项控制器回归。首跑再次出现2个错误：crash_overflow与expired_budget都在SIGKILL后由finish先检查输出/期限，尚未到wait便抛错；随后close的killpg权限错误覆盖原分类，并出现Popen未回收ResourceWarning。日志只证明Python尚未记录直接child回收，不据此称OS进程持续存活；已知警告中的两个PID之后只读检查均ESRCH。

Child.crash现在在成功发出SIGKILL后先wait，使用独立REAP_TIMEOUT=5秒清理窗口，再调用原finish。该步骤不刷新业务绝对期限；输出超额、过期、残行、stderr及多余closed仍拒绝，双管道EOF及-9资格仍必须成立。reap超时明确storage_check_child_reap_deadline。普通finish仍先drain再wait，避免正常child写满管道与父等待互锁；close仍执行原完整进程组清理，不忽略killpg故障或后代。该清理预算不构成内核kill或整个进程组的硬实时保证。

测试在五种原故障的with内部、__exit__之前读取缓存returncode==-SIGKILL；不调用poll/wait替控制器完成回收。相同8项回归修后全部通过、无ResourceWarning，真实SQLCipher的15组目标/拒绝/WAL恢复旅程再次通过。该项此前的动态回归缺口已关闭；旧权限失败/拒绝保留原身份，不改写`.cache/storage-recovery/`。本轮源码、首失败与修后结果见`.cache/login-framing/storage-controller.json`、`storage-controller-fixed.json`、`storage-native.json`及[进度E-STORAGE-REAP-01](../progress.md)。正式供钥、持久授权及RF-02整体继续开放。

## Host授权与真实SQLCipher事务组合

此前2026-11-05完成RF-02中当前Host与数据库交界的受限实现。固定权限`host.storage.read/write`与内存记录权限独立，scope均为self，原manifest最多8项声明的预算保持。Rust/TS声明、共享合法/拒绝样例、Host及本地JS入口同批切换；SDK声明能力不提供数据库JS入口。数据库依赖仍只在根workspace之外的验证工具；空宿主、事件服务与KeyOwner不增加数据库连接或裸钥接口。

私有`authorized.rs`唯一拥有连接，固定创建Host、plugin和数据库外预期目标；加密上下文增加固定plugin，记录以BLOB和正整数版本同事务存放。单连接、单在途候选、独占借用，无队列/线程/自动重试。读取从同一SQL取得值和版本，候选缓冲可清理；版本SQL返回后再次复核当前Host原票据才交付明文，避免查询阻塞跨过授权有效期。候选写在IMMEDIATE事务内完成值与版本更新，COMMIT前复核，拒绝显式回滚；回滚失败、提交未知和关闭故障各有可见静态终态，放弃候选后连接保守失效。提交准入与提交结果分别定义，不声称能撤回COMMIT期间自然跨过TTL的操作。

真实组合旅程覆盖无批准、仅内存权限、独立读写批准、在途读写撤权、重新批准不复活旧票据、同名已批准的另一Host、取消及放弃候选、空BLOB/65,536字节/超一边界、新Host和新进程重新批准。拒绝后读取原值，并由随后合法提交的精确版本递增核对先前候选未消耗提交版本。新进程不能从数据库恢复CallTicket、会话或批准；正常新写、显式关闭、未批拒绝和新批准后再读取/写入已实际执行。

完整控制器退出0、1.318秒，报告`passed=true`、`temporary_materials_removed=true`。共16个顶层旅程组，包含原目标交换、错钥/损坏及post-COMMIT SIGKILL/WAL恢复，数量不代表独立业务场景数。授权组由两个不同进程实际运行，并夹入错目标拒绝及关闭文件摘要不变，再正确重开恢复；完整64KiB值曾实际写入，最终关闭DB77,824B，不以文件体积或本次耗时推断性能。检查实际DB/WAL/SHM和编码报告中的具体合成标记、上下文、plugin、候选及最大值模式、原钥和目标raw/hex字节；扫描不是全部泄露审计。原始报告及每个tool/core模块、原生库/头文件、锁文件和可执行文件身份见`.cache/storage-authorization/storage-report.json`。

负面对照仅在缓存复制该轮工具，保留Host身份检查、精确省略最终StorageWrite票据复核；同一业务旅程在“准备写→撤权→提交”处实际检出错误提交，变异工具退出1、`storage_authorization_check_failed`，控制脚本退出0且临时文件已清理。它证明该授权边界有有效回归，不能描述为旧生产漏洞。缓存夹具首次未规整macOS临时目录导致NOFOLLOW拒绝，静态失败保留；只修正缓存路径，同一已编译副本随后通过否定对照，未更改生产打开标志。证据见`.cache/storage-authorization/negative-control/`。

该轮完整M1脚本第一次在编译时因磁盘耗尽失败，未执行的阶段不计通过。仅删除`target/debug/incremental`可重建缓存，释放2,632,536,064B，源码、历史证据和数据库文件未删除；关闭本次构建的增量缓存后完整脚本退出0、83.839秒：265项Rust功能＋1doc、56项SDK/Web、87项Python，5项原忽略/0过滤、20项真实Rust网络已含，格式/严格all-targets Clippy/类型/debug/空宿主及四CLI通过。独立存储工具fmt和严格Clippy、workspace锁定离线Release通过；最终文档检查另记validation。没有重跑浏览器或性能，不将上一轮常规/持续负载结果算作该轮测量。

契约版本 1 在此范围内通过评审（Reviewed）。核对实现与调用方的权限时序、事务、错误及所有权，未发现阻断问题。该轮没有直接注入数据库组合的自然TTL、停用/同ID重装、错误plugin、版本耗尽、ROLLBACK/COMMIT/close故障；相关设计行为明确保留，不能借核心Host测试宣称这些联合路径均已实测。该轮当时没有关闭可信供钥/失钥恢复、持久批准及独立当前撤销来源、文件/网络隔离候选；本轮有限独立恢复和后续生命周期结果按本文对应章节单独登记，不追溯改写旧报告，也不需要提前完成全部M2/M3/M4才结束M1。完整源码基线/最终差异、命令、失败与产物身份汇总于`.cache/storage-authorization/validation.json`。

## 真实事务失败与自动回滚恢复

本轮将故障设置限制在适配器私有`authorized/failures.rs`，不导出Connection或给插件增加SQL接口；沿用原加密/HMAC、FULL同步、单连接和当前Host授权，不引入mock数据库、额外线程、依赖或版本迭代。

第一组使用连接私有TEMP表的真实deferred外键约束，让UPDATE成功但COMMIT失败。适配器必须保留`storage_commit_unknown`、拒绝原连接继续读写；显式close后新Host仍无批准，新批准才可核对实际原值/版本，再提交新操作。它验证错误分类和恢复边界，不把约束错误外推为断电或所有文件I/O提交结果。

第二组临时将当前连接的max_page_count设为当前页数，用合法64KiB候选触发SQLITE_FULL。真实引擎已自动回滚，但旧适配器仍执行ROLLBACK，因此误报`storage_rollback_failed`并退役连接。新回归在旧逻辑实际红，精确子进程静态码`storage_failure_check_failed`，见`.cache/keychain-source/capacity-red-report.json`；最初完整控制器只保留通用失败，另行记录具体原因，没有把它冒充已通过。

修复将事务清理收敛为唯一私有helper：先核对is_autocommit，已经自动结束则不再次ROLLBACK，原`storage_write_failed`继续可见，原值和版本保持、干净连接可继续；仍活动时显式ROLLBACK，真正清理失败才退役并报告。准备失败、取消和最终授权拒绝复用同一规则，Drop仍先保守退役再兜底；COMMIT报错后的未知与退役保持。依据是已核验官方SQLCipher头文件的sqlite3_get_autocommit说明和锁定rusqlite0.41.1实际实现，不靠错误字符串判断事务状态。

容量旅程在同一连接还原原max_page_count，让同一64KiB候选真正提交成功，再单独恢复原标记，各版本精确递增；关闭后新Host重开、核对值和版本并完成新写。该对照把输入合法性与数据库容量分开，没有关闭保护或增大应用输入预算。最终真实17组控制器、红绿源码与产物、资源清理及整套检查统一见`.cache/keychain-source/validation.json`；不将现代Keychain签名拒绝算成供钥组合通过。

## 官方来源与复现

2026-11-05从发行方一手入口取得[SQLCipher4.20.0](https://github.com/sqlcipher/sqlcipher/releases/tag/v4.20.0)、[固定构建说明](https://github.com/sqlcipher/sqlcipher/blob/v4.20.0/README.md)、[设计](https://www.zetetic.net/sqlcipher/design/)与[API](https://www.zetetic.net/sqlcipher/sqlcipher-api/)，以及[rusqlite0.41.1](https://github.com/rusqlite/rusqlite/releases/tag/v0.41.1)及固定清单/build.rs。实际发布包经Cargo锁文件校验，从crates.io取得rusqlite0.41.1/libsqlite3-sys0.39.1，包清单指向rusqlite官方仓库。标签树中的sys0.39.0与本轮锁定的已发布sys0.39.1分别记录，不混写为同一事实。来源URL、HTTP状态、原始文件摘要及发布包副本见`.cache/storage-native/official.json`与`published/`。

下面是本轮macOS/CommonCrypto构建的同等复现方式。从仓库根目录运行，先准备固定Rust工具链、Apple命令行开发工具、make、pkg-config与Python3；它只下载依赖并在本地构建，不安装全局库或启动网络服务。原生源码压缩包SHA256为本轮官方获取内容的固定校验值；不据此声称该值是发行方另行签名的摘要。

```sh
(
set -eu
storage_repo="$PWD"
storage_root="$storage_repo/.cache/storage-native-reproduce"
storage_source="$storage_root/source/sqlcipher-4.20.0"
storage_prefix="$storage_root/install"
storage_cargo_cache="${CARGO_HOME:-$storage_repo/.cache/cargo}"
mkdir -p "$storage_root/source" "$storage_root/build" "$storage_prefix/lib/pkgconfig" "$storage_prefix/include/sqlcipher"
curl --fail --location --max-time 180 --max-filesize 37748736 \
  https://codeload.github.com/sqlcipher/sqlcipher/tar.gz/refs/tags/v4.20.0 \
  --output "$storage_root/sqlcipher-4.20.0.tar.gz"
python3 - "$storage_root/sqlcipher-4.20.0.tar.gz" <<'PY'
import hashlib, pathlib, sys
if hashlib.sha256(pathlib.Path(sys.argv[1]).read_bytes()).hexdigest() != "38705f51b61ac0636a5fd064f9a77fafabc7227b2aa2513f1b14c8bb1102affc":
    raise SystemExit("source_sha256_mismatch")
PY
tar -xzf "$storage_root/sqlcipher-4.20.0.tar.gz" -C "$storage_root/source"
cd "$storage_root/build"
"$storage_source/configure" --prefix="$storage_prefix" --with-tempstore=always \
  --disable-tcl --disable-shared --enable-static \
  'CFLAGS=-O2 -DSQLITE_HAS_CODEC -DSQLCIPHER_CRYPTO_CC -DSQLITE_EXTRA_INIT=sqlcipher_extra_init -DSQLITE_EXTRA_SHUTDOWN=sqlcipher_extra_shutdown -DSQLITE_OMIT_LOAD_EXTENSION' \
  'LDFLAGS=-framework Security -framework CoreFoundation'
make -j4 sqlite3.c sqlite3.h
cc -O2 -fPIC -DSQLITE_HAS_CODEC -DSQLCIPHER_CRYPTO_CC \
  -DSQLITE_EXTRA_INIT=sqlcipher_extra_init \
  -DSQLITE_EXTRA_SHUTDOWN=sqlcipher_extra_shutdown \
  -DSQLITE_TEMP_STORE=3 -DSQLITE_THREADSAFE=1 \
  -DSQLITE_OMIT_LOAD_EXTENSION -DSQLCIPHER_OMIT_LOG \
  -DSQLITE_DEFAULT_FILE_PERMISSIONS=0600 -c sqlite3.c -o sqlcipher.o
ar rcs "$storage_prefix/lib/libsqlcipher.a" sqlcipher.o
cp sqlite3.h "$storage_prefix/include/sqlcipher/sqlite3.h"
cat > "$storage_prefix/lib/pkgconfig/sqlcipher.pc" <<'PC'
prefix=${pcfiledir}/../..
libdir=${prefix}/lib
includedir=${prefix}/include/sqlcipher
Name: SQLCipher
Description: Official SQLCipher 4.20.0 with system CommonCrypto
Version: 3.54.1
Libs: -L${libdir} -lsqlcipher
Libs.private: -framework Security -framework CoreFoundation
Cflags: -I${includedir}
PC
cd "$storage_repo"
CARGO_HOME="$storage_cargo_cache" rustup run 1.99.1 cargo fetch --manifest-path tools/storage-check/Cargo.toml --locked
CARGO_HOME="$storage_cargo_cache" python3 -m scripts.checks.sqlcipher --sqlcipher-prefix "$storage_prefix"
)
```

`Version: 3.54.1`是SQLCipher所基于的SQLite接口版本，SQLCipher身份由运行期独立核对。控制脚本显式提供原生prefix，只对这次构建设置SQLCIPHER/PKG_CONFIG变量，并使用锁定、离线Cargo构建；普通`check_m1`不隐式下载或编译这套原生依赖。工具依赖单独锁定，生产workspace锁文件和依赖图保持原样；此前Host组合加入本地`ekdys-core`，本轮恢复模块复用根已有的ring/nix精确版本，未引入原根及工具之外的新外部版本。SQLCipher为BSD-3-Clause，rusqlite/libsqlite3-sys为MIT，ring为Apache-2.0 AND ISC；原生库和验证依赖不进入两个宿主产物，验证工具构建体积不代表产品成本。

## 性能与完整保护的后续验证

加解密、页完整性校验及内存清理存在成本，本轮旅程耗时不能充当加密读写基准。当前已验证系统CommonCrypto、WAL和事务提交；尚未测量加密相对未加密的吞吐、延迟、CPU或RSS差异，不能给出固定损耗百分比或低配结论。后续对照须用相同合成数据、索引、事务大小、WAL及FULL同步，分别测冷/热读取、小事务、批量写入、并发读取与故障后恢复，连同尾延迟和内存成本判断。普通SQLite仅可用于独立合成性能对照，不能成为产品回退路径。

优化优先减少不必要的读写、序列化和复制、复用有明确owner的连接/预备语句、按业务确认边界合并事务，并限制缓存及等待时间；不得关闭HMAC、降低密钥强度或同步等级、落盘明文缓存，亦不能因缓存而绕过撤权/锁定复核。正式供钥、轮换和恢复成本须与存储组合测量；原始随机钥模式的本轮结果不等于完整钥保管的成本。后续[引导校验值改动](startup-files.md#引导凭据的单向校验值)使事件服务的原始随机登录令牌不再写入配置文件或长期会话状态，但摘要不是加密，TLS私钥PEM仍是受文件权限保护的可读私钥文件。需按[参考信任边界](reference-boundary.md)落实正式秘密保管后，才能讨论完整链路的静态秘密保护。

现有证据关闭原生适配、受信预期目标绑定、上述单点进程崩溃恢复、当前Host×SQLCipher授权接口及本轮外部受信root下独立恢复的必要前置；控制器直接child回收缺口此前已由E-STORAGE-REAP-01修复，既有适用整套检查已包含原8项故障回归，本轮集成结果另记[进度](../progress.md)。正式独立认证、平台钥保管、持久授权绑定、轮换、旧备份权限对账、任意崩溃点/断电及正式持久确认、完整OS隔离与低配/NAS性能继续开放，不能以独立数据库验证代替这些产品保证；当前RF-02有限参考组合与M1结论见[收尾核对](closeout.md)。机密数据产品门槛见[数据保护规范](../../security/data-protection.md)，选型依据见[候选研究](protection.md#持久化候选研究与下一步)。
