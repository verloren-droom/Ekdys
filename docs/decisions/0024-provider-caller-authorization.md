# ADR-0024：供钥调用者证明与独立选择批准

- 状态：Accepted，仅当前受信控制器、加密供钥记录、本地流接收者校验及Linux TPM系统凭据接线；实际验证和平台范围单独登记，Linux TPM实机尚待验收。
- 日期：2026-11-07。
- 复核：核心实现与CLI互相检查，真实进程旅程核对分阶段读取和失败收尾，文档核对选择权威与平台边界；同任务协作，不是独立安全审计。
- 关联：[供钥契约](../contracts/host/provider-record.md)、[路线图](../development/roadmap.md#m2步骤与依赖)、[进度](../development/progress.md)。

## 问题与约束

供钥响应签名证明提供方身份；公开请求和pipe类型均不能证明调用者身份。仅持有供钥记录主密钥的旧调用流程，没有独立的调用者证明。只签宿主请求中的nonce，会让相同请求和已保存的调用者签名被重新送入另一个供钥进程。

调用者必须批准自己独立选定的记录摘要、部署、快照摘要和用途上限。不得从挑战或待验文件学习这些期待，也不得新增一个会被应用文件共同回退的本机current文件来宣称全局最新。

## 决定与所有权

每份不可变加密供钥记录绑定一个调用者公钥，沿用原精确快照和用途mask；调用者公钥与供钥响应签名方公钥不同。记录明文160B，封套208B／416hex，绑定必填响应状态；不留缺调用者或零状态的旧格式兼容。重封装保持全部字段。

窄模块`provider_record::call`只拥有公开选择、规范挑战和调用者证明。提供方以独立输入的记录摘要、部署、调用者信任以及本次规范请求构造240B挑战，再加入新的系统随机nonce。证明签名覆盖专用域及完整挑战；挑战的成功和失败均消费原owner，只有成功才产生不可复制、不可直接构造的`AuthorizedProviderCall`。

`--fetch`先读112B公开请求并刷新挑战，再读64B证明。证明成功后才读取32B供钥记录主密钥和EOF、进行记录I/O。完整记录摘要、AEAD和规范校验之后，记录owner再次核对实际绑定的调用者公钥、用途和快照。更改CLI调用者信任并用另一钥合法自签，仍不能越过记录内的绑定。

调用者通过`--authorize`独立提供精确记录摘要、部署、快照摘要和用途上限；种子只走定长匿名管道。全部选择和种子派生的公钥匹配挑战后，才签署完整帧。原用途mask在调用者与记录两边各自限制；Recovery仍独占，Maintenance仍是原维护用途，不变为命令级ACL。

`provider_record`继续唯一拥有密文读取、认证、不可覆盖保留和192B供钥响应。`private_file`保持唯一文件操作；`startup_provider`保持原宿主请求与响应验证。CLI只组装这些owner。原无调用者证明的`respond`接口直接移除，唯一响应入口消费已授权token，不再接收可另行替换的请求或选择字段。

## 不含供给根的加密拒绝记录

需要区分可认证的拒绝政策与无法认证签名方的失败。响应签名种子与供给根原来位于同一加密记录；主密钥或记录文件不可用时，后端没有认证该种子的能力，不能把解密／I/O错误捕获为签名Locked、Missing或Unavailable。

记录状态现在必填：Ready保存非零供给根；Locked、Missing、Unavailable保存严格全零根槽，仅保管响应签名能力和原精确选择／调用者策略。原封存入口仍生成Ready；显式`--seal-refusal`只接收供钥记录主密钥和响应签名种子，不接收供给根。两种入口共用唯一内容保留与规范认证，旧零状态直接拒绝，没有默认Ready或格式猜测。

`--fetch`继续消费同一调用者证明，先认证完整记录和真实调用者／用途／部署／快照，再由记录内状态决定响应；CLI不能临时覆盖状态。协议层用类型化决定共享唯一签名编码器，拒绝响应沿原192B域和本次nonce签名，摘要／根槽全零。重封装保持状态与全部策略，不能将拒绝转成Ready；不同状态的同目标封存明确冲突，不覆盖已有文件。

拒绝只说明可信签名方对本次精确选择的政策。Missing不证明OS文件已缺失，Locked不代表系统钥库已锁定或原数据库连接关闭，Unavailable不伪造系统错误；三者都不交付供给根。实际缺失／错误主密钥、记录缺失或不可认证仍静态失败且没有192B响应。独立选择拒绝记录也不撤销旧Ready记录、主密钥或已交付根，全局当前选择与系统保管仍须由各自权威验收。

同批验证包括三种真实拒绝记录／响应、调用者与精确策略拒绝、拒绝帧重放／篡改、无根规范及旧零状态拒绝、同内容确认／第三状态冲突、重封装保状态，以及真实Host启动与SQLCipher冷解锁的保态、新明确选择／批准恢复。验证结果只见进度与封存证据。

## 显式供钥身份更换

原普通封存要求控制器重新提供供给根，主密钥重封装则保持原调用者与响应签名身份。调用者或签名身份需要更换时，采用显式`ProviderIdentityPlan`：先独立给出源记录hash、部署及目标caller公钥，再接收原主密钥、新主密钥和新签名seed。无需从记录导出原签名seed或供给根，也不输入原caller seed；仅换caller时显式再次供应原响应seed。

`--replace-identity SOURCE SOURCE_HASH DEPLOYMENT DESTINATION CALLER_KEY`只从定长pipe接收oldmaster32＋newmaster32＋newsigningseed32＋EOF。新外层主密钥必须改变，caller或响应签名公钥至少一项实际改变；只有身份均不变时明确`provider_record_identity_unchanged`。独立目标保留原部署、快照pin、用途、状态和根，Ready及三种拒绝、正常用途与Recovery使用同一转换路径。

`rewrap`、身份更换与下述快照绑定更新共用私有transfer，沿同一源外部hash／AEAD／规范认证、实际双目录分离、固定source→destination非阻塞lease和retain；不另造writer、current、注册表或通用字段编辑器。目标只创建或完整认证相同payload后同步确认，第三内容拒绝，源保持。身份更换的角色判同拒绝已知的新旧主密钥／签名seed交叉复用，以及新caller与原响应公钥、新响应公钥与原caller交叉复用，保留最终payload的非零及根角色检查；无法证明未知caller私钥与其他角色没有复用。

身份替换只隔离新记录与新接收信任所选择的身份。caller泄露须实际更换caller，响应seed泄露须更换signer，并由部署方独立向新实例交付新公钥信任；不能用原泄露signer自行授权换钥或从回执／挑战自动学习期待。旧记录、原主密钥及合法原caller仍可供钥，原signer在旧trust下仍可签新挑战。主密钥或根曾泄露时，身份更换及外层重封装不能撤回已有根、已打开连接或副本；数据钥及全局退役另验。系统保管、OS最终接收者及独立最新权威不因本入口完成而取得资格。

## 显式绑定快照更新

启动快照更新配置／状态期待或存储选择后，即使解锁根和供钥身份保持，整文件摘要也会改变。重新普通封存会要求控制器再次取得原根和响应签名seed。采用窄接口`ProviderSnapshotPlan`，独立选择源记录、部署和新快照摘要；只输入旧／新主密钥，认证源后改变绑定摘要及外层主密钥，保留原部署、用途、状态、caller、signer和根。CLI为`--update-snapshot`，精确参数与错误顺序见[绑定快照契约](../contracts/host/provider-record.md#绑定快照更新)。

转换复用原transfer及不可覆盖保留，不引入新writer或current事务；主密钥及快照摘要均须实际改变，目标同内容可认证确认，第三内容拒绝，unknown须同输入显式确认。转换不读取新启动快照，也不能证明新快照仍由原根解锁，该条件及两项新选择须由独立保管方确认和交接。它不发布系统当前记录、不撤销旧记录或已交付根，也不恢复Host许可或取得平台保管验收。

## 受信进程供钥控制器

调用者证明和提供方响应原来主要由测试控制器串联。生产`provider_process`现在拥有一次真实fetch子进程、三条匿名FIFO及固定Zeroizing捕获；公开计划固定显式绝对路径、记录／部署／快照／用途和调用者信任，不保留秘密或进程。子进程不继承环境、不查PATH，使用Unix中立工作目录；可执行文件及其安装位置仍须由可信部署方保证，绝对路径本身不认证程序来源。

控制器先校验独立请求与调用者实际公钥，拒绝零钥及已知caller seed／master复用。读取规范挑战后，除了原policy选择校验，还必须核对挑战内112B与本次原Host请求完全相等，包括nonce；仅相同快照／部署／用途不能代替本次请求绑定。随后复用原policy在控制器内生成调用证明，不增加第二个签名进程，调用者seed不交给fetch。证明和master在本地校验通过后发送，fetch仍先验证证明再读master；没有新增证明接收确认帧，不能声称master发送前fetch已验证。

每次交换复用同一绝对deadline与取消信号，stdout仅允许完整挑战行加192B、stderr最多1024B，精确边界后多探一字节；已观察到非空提供方stderr即拒绝，之后不再授权或发送秘密，但不承诺两条独立流的全序；只有两路EOF、空stderr、成功退出并回收直接child后才交付。所有异常以静态错误报告，不回显子进程内容，不使用普通Vec保存响应或诊断，不自动重试或缓存补供。超时／取消也先由原owner收尾，Drop只负责同一直接child的异常兜底，不承诺任意子孙隔离或内核回收硬期限。

`--supply`是该控制器的受信pipe组装入口：精确176B公开请求＋caller seed＋master输入，输出仅192B。必填十进制`TIMEOUT_MS`处于1至5000ms；从上游读取前建立单绝对期限，覆盖176B及EOF、原fetch交换和最终192B交付，不分阶段重置。三种supply模式均借用stdin、独占stdout的CLOEXEC复制FD，预检与最终交付使用同一输出端点；只关闭自有复制，不关闭调用方原FD。I/O临时非阻塞作用于共享OFD，操作后显式恢复，失败明确拒绝；stderr静态错误单次非阻塞尽力报告，背压仍非零退出。进程创建／回收和普通文件I/O非硬实时，外层owner继续监督进程寿命。Host保持原nonce／独立公钥认证、管理员proof、freshyes及最终授权；pipe模式不取得OS接收者、系统保管或独立当前资格。实际结果只见进度证据。

## 显式OS接收者校验

密码学caller证明验证调用签名能力；交付通道另由显式`--supply-peer TIMEOUT_MS RECIPIENT_UID RECIPIENT_PID PROVIDER RECORD RECORD_HASH DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY`组装。受信launcher独立选定接收子进程UID／PID、持其生命周期，并先建立真实私有AF_UNIX SOCK_STREAM连接，再把端点继承为CLI的stdout。不能由待验端点自报期待，也不能用继承socketpair替代独立连接证明。

窄模块local_peer只负责内核对端凭据读取与精确比对；supply_io独占CLOEXEC复制后的稳定FD、临时非阻塞恢复及同一全交互期限。CLI在读取176B及启动fetch前完成核对，结果只向同一FD写192B，最后关闭自有复制而不关闭调用方原FD。provider_process继续只管fetch，Host继续验签／nonce及授权。原pipe模式保持独立，无peer失败回退。

OS凭据是connect／listen时快照。接收进程合法转交FD或数据无法被此入口阻止，PID也不证明代码签名、可执行文件来源或永久身份；完整隔离仍须系统政策和资源owner配合。当前参考限macOS，Linux有明确分支但未获真机证据，其余Unix拒绝unsupported；不外推全Unix资格。精确接口与错误见[OS接收者契约](../contracts/host/provider-record.md#os接收者校验)，结果只见进度。本入口不替代系统主密钥／caller seed保管或独立当前权威。

## Linux TPM系统来源与显式写入

系统保管与独立当前选择合并使用同一Linux TPM-only凭据，不再新增一套authority协议。显式`--supply-system`从原stdin只接112B＋EOF，以独立服务euid管理的系统密文解出96B caller seed／master／当前record摘要；该owner与接收者UID分离，密文不属于应用备份集合，工具、路径、凭据名和公开策略由受信launcher固定。应用不能通过另传旧RECORD_HASH选回旧记录。SystemCredentialPlan管理来源与读取，借其构造的SystemCredentialWritePlan拥有显式写入计划，私有process统一监督官方helper；CurrentSelection在最终响应写出前按原规则复核同一密文SHA-256，变化拒绝，不重解密或自动重试。

记录摘要继续沿原完整记录认证绑定快照、部署、用途和caller，Host沿原nonce／签名认证响应。官方systemd v262.2为参考版本，拒绝host-only／null，四类TPM-only读取标识依据固定上游源码，`--refuse-null`及非交互选项按官方手册；来源、精确API和错误见[系统托管契约](../contracts/host/provider-record.md#系统托管与独立当前选择)。独立保管方通过显式initial／update管理来源，消费入口不从应用文件自动重建。恢复及旧来源政策仍属保管方；authority自身／整机回退、已交付根撤销及合法接收者转交FD／数据均未解决。当前macOS没有Linux TPM环境，合成工具夹具不提供实机资格，Apple保留项不变。

系统写入仅接caller seed32＋记录master32；原provider_record先认证独立hash／部署、完整AEAD及真正caller绑定，并拒绝已知角色复用，不导出或重新供应供给根／响应seed。记录lease结束后才取得实际独立系统目标目录lease，调用官方`--with-key=tpm2 --tpm2-device=auto --tpm2-pcrs=PCRS encrypt - -`；PCR必须由部署方明确选择，严格规范且非空。新写入及相同内容确认限定literal PCR、TPM-only pinned-SRK单标识、精确PCR mask和SHA-256 bank，完整认证仍交官方helper；候选解密回验精确96B后才沿原private_file创建／替换，不影响原四类读取许可。

initial只创建或认证相同供给／政策后同步确认；update以独立旧系统密文hash限制替换，已安装相同新内容可先确认，用于丢回执后的相同输入恢复。CLI复用原supply_io的64B＋EOF限时输入、稳定FIFO输出和单总期限；unknown不自动回滚／重试。精确API、命令及错误见[系统写入契约](../contracts/host/provider-record.md#系统凭据初始化与更新)。公开store仅Linux，其他Unix先验公参后、输入秘密前拒绝；helper来源、ACL、独立服务账号和PCR测量政策仍由部署方保证。同一TPM密文备份不构成独立Recovery可用性，系统写入不关闭产品恢复保管、全局当前或根撤销门槛。

## 成本、边界与验证

本设计复用现有ring Ed25519和系统随机源；OS对端识别沿nix socket平台适配，激活memoffset0.9.1（MIT）及其构建依赖autocfg1.5.1（Apache-2.0或MIT），用途及来源见上游[memoffset](https://github.com/Gilnaa/memoffset)与[autocfg](https://github.com/cuviper/autocfg)，精确版本以锁文件核对。不另造密码算法、后台服务、线程、常驻FD或逐消息处理；supply-system额外执行一次受信解密子进程并回收，离线系统写入执行加密及解密回验，已有目标还须先解密认证。系统凭据AES256-GCM由官方工具承担。每次供钥仍有固定240B挑战、调用者签名及验证；记录多32B调用者公钥。全部supply及系统写入输出均有一次FD复制，peer／system供给另核内核对端凭据，结束时释放自有FD；各阶段共用同一总期限，不承诺内核I/O硬期限。实际成本按证据核对，不从结构推导性能资格。

调用者证明不加密本地管道，也不认证最终收件进程的OS身份。受信控制器仍须拥有并限制管道、调用者种子、供钥记录主密钥及独立期待；不能给不可信调用方这些秘密，再宣称本机制抵御该调用方。已泄露主密钥可能直接解密记录，该问题须由保管和泄露处置解决。

独立期待批准只证明本次明确选择。全部可信输入一起回退、全局当前权威、系统供钥、调用者OS隔离、旧根／副本退役及Host授权仍各自验收。失败不交付根、不补供缓存或自动重试；输出失败可能已有部分交付，不能追溯撤回。

验证覆盖合法流程、换CLI信任后自签的实际绑定拒绝、证明重放／篡改、独立选择与两侧用途上限、旧记录格式拒绝、证明失败后预排主密钥未被读取、精确帧／输出预算、原文件保态及新合法请求和freshyes恢复。结果与失败只在进度台账及原始证据维护。
