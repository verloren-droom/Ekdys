# 加密文件供钥契约

- 状态：Draft；已有受信控制器、显式OS接收者校验及Linux TPM系统凭据接线，当前执行结果及平台范围见[进度](../../development/progress.md)；独立契约评审仍待完成。Linux TPM实机尚待验收，不代表完整OS主体隔离、系统保管或全局防回退已通过。
- 提供方：独立`ekdys-key-provider`单次进程；调用方：持有独立调用者签名能力的受信控制器；消费方：[受保护启动接收端](event-sessions.md#受保护的启动凭据交接)。
- 所有权：`provider_record`独占记录认证、调用者公钥绑定、用途与记录状态校验、供钥或拒绝签发；私有`call`模块维护调用计划、单次挑战、证明与消费式授权；`provider_process`拥有一次受信fetch子进程、管道和回收，复用独立调用策略；`local_peer`负责内核OS对端凭据识别及独立UID／PID比对，私有`supply_io`借用stdin／stderr、拥有稳定输出的复制FD，负责期限、传输和标志恢复；`system_credentials`拥有系统密文来源、显式初始化／更新、96B供给及交付前当前选择复核，私有`process`监督受信加密／解密子进程；`startup_provider`维护应用公开请求及192B响应认证。应用文件操作、AEAD分别复用原`private_file`、`AuthorizationKey`，系统写入先复用`provider_record`认证所选记录，TPM／AEAD认证交官方systemd-creds，Host保持运行授权与最终检查。

## 独立输入和保管边界

记录绑定非零部署ID、非零快照摘要、显式状态、响应签名seed及一个调用者公钥；仅Ready记录包含非零供给根，Locked／Missing／Unavailable记录的根字段必须全零。用途允许名单为`startup,storage,state-recovery,maintenance`的显式非空子集，或仅`recovery`；拒绝空项、重复、未知项及正常／恢复用途混合。`maintenance`授权整个既有维护用途，不是每条维护命令的独立ACL。

供钥记录主密钥是外部独立生成的随机32B，不是口令，不保存在记录、普通钥文件、argv、环境或日志。供钥记录主密钥与响应签名seed非零且不同；Ready记录的非零供给根还须与两者不同。创建拒绝记录只输入主密钥和响应签名seed；其全零根字段不作为可交付根，也不读取或保管实际供给根。调用者seed须另外独立生成并保管，调用者公钥必须与响应签名公钥不同，记录创建与认证打开都拒复用为`provider_record_key_reuse`。这些接口只验证实际持有秘密的角色判异及两公钥不同，不接收调用者seed，不能将其结果视为已验证该seed与供钥记录主密钥／供给根不同。

记录规范明文保持160B；下表采用从零起算、右端不含的字节位置。

| 位置 | 内容与规范 |
| --- | --- |
| `0..16` | 非零部署ID |
| `16..48` | 非零快照pin |
| `48` | 非空且正常／恢复隔离的用途mask |
| `49` | 必填状态：Ready=`1`、Locked=`2`、Missing=`3`、Unavailable=`4` |
| `50..64` | 全零保留区 |
| `64..96` | 非零响应签名seed |
| `96..128` | Ready为非零供给根；三个拒绝状态必须全零 |
| `128..160` | 非零调用者公钥 |

独立用途域、随机32B salt／HKDF-SHA256／ChaCha20-Poly1305生成208B封套，以416位小写hex保存。状态与其余字段一起受AEAD认证；拒绝未知状态、旧状态字节`49=0`及状态／根不一致，不保留旧格式解析。记录摘要必须是非零32B的64位小写hex，外部整文件摘要先于AEAD认证。当前记录、快照摘要、部署和用途须由各可信选择方独立提供，不能从挑战、记录本身或待验应用文件学习。

## 单次进程接口

| 命令 | 精确管道输入 | 输出和效果 |
| --- | --- | --- |
| `ekdys-key-provider --seal RECORD DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY` | `master32+signing_seed32+root32+EOF`，96B | 写入Ready状态；`provider_record_ready HASH PUBLIC_KEY`完整行且退出0；只创建或认证全部相同内容后同步确认 |
| `ekdys-key-provider --seal-refusal RECORD DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY STATUS` | `master32+signing_seed32+EOF`，64B | `STATUS`仅`locked`／`missing`／`unavailable`；`provider_record_refusal_sealed HASH PUBLIC_KEY`完整行且退出0；不读取供给根，创建或确认相同拒绝记录 |
| `ekdys-key-provider --fetch RECORD RECORD_HASH DEPLOYMENT CALLER_KEY` | 先`request112`，挑战刷新后`proof64+master32+EOF` | 先`provider_call_challenge HEX480`完整行，成功后192B响应；完整协议且退出0才确认 |
| `ekdys-key-provider --supply TIMEOUT_MS PROVIDER RECORD RECORD_HASH DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY` | `request112+caller_seed32+master32+EOF`，176B | 本进程批准一次真实fetch子进程的挑战，完整回收后只向pipe交付192B响应；无挑战行或回执 |
| `ekdys-key-provider --supply-peer TIMEOUT_MS RECIPIENT_UID RECIPIENT_PID PROVIDER RECORD RECORD_HASH DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY` | `request112+caller_seed32+master32+EOF`，176B | 先按独立UID／PID核对stdout已连接的AF_UNIX流对端；完整fetch及回收后，只向同一FD交付192B响应 |
| `ekdys-key-provider --supply-system TIMEOUT_MS RECIPIENT_UID RECIPIENT_PID SYSTEMD_CREDS CREDENTIAL_FILE CREDENTIAL_NAME PROVIDER RECORD DEPLOYMENT SNAPSHOT_HASH PURPOSES CALLER_KEY` | `request112+EOF`，112B | Linux TPM系统凭据提供caller seed／master及独立当前记录摘要；接收者校验、原fetch及系统密文当前复核通过后，沿同一已连接本地流交192B |
| `ekdys-key-provider --initialize-system TIMEOUT_MS SYSTEMD_CREDS CREDENTIAL_FILE NAME RECORD RECORD_HASH DEPLOYMENT PCRS` | `caller_seed32+master32+EOF`，64B | 认证所选记录及实际caller绑定，以显式TPM PCR政策创建系统凭据或确认已安装的相同供给／政策；`system_credentials_stored CREDENTIAL_HASH RECORD_HASH`完整行且退出0 |
| `ekdys-key-provider --update-system TIMEOUT_MS SYSTEMD_CREDS CREDENTIAL_FILE NAME RECORD RECORD_HASH DEPLOYMENT PCRS OLD_CREDENTIAL_HASH` | `caller_seed32+master32+EOF`，64B | 认证所选记录，按独立旧系统密文摘要更新；已安装相同供给／政策时同步确认；回执同初始化 |
| `ekdys-key-provider --authorize RECORD_HASH DEPLOYMENT SNAPSHOT_HASH PURPOSES` | `caller_seed32+challenge240+EOF`，272B | 仅向pipe输出64B调用证明，完整证明且退出0才确认 |
| `ekdys-key-provider --rewrap SOURCE SOURCE_HASH DEPLOYMENT DESTINATION` | `old_master32+new_master32+EOF`，64B | `provider_record_rewrapped HASH PUBLIC_KEY`完整行且退出0；认证源后保存或确认相同规范内容 |
| `ekdys-key-provider --update-snapshot SOURCE SOURCE_HASH DEPLOYMENT DESTINATION SNAPSHOT_HASH` | `old_master32+new_master32+EOF`，64B | `provider_record_snapshot_updated HASH PUBLIC_KEY`完整行且退出0；认证源后只更新绑定快照摘要并以新主密钥保存独立目标 |
| `ekdys-key-provider --replace-root SOURCE SOURCE_HASH DEPLOYMENT DESTINATION SNAPSHOT_HASH` | `old_master32+new_master32+new_root32+EOF`，96B | `provider_record_root_replaced HASH PUBLIC_KEY`完整行且退出0；认证Ready源后，同时更换供给根、绑定快照摘要及记录主密钥，保留原身份和用途 |
| `ekdys-key-provider --replace-identity SOURCE SOURCE_HASH DEPLOYMENT DESTINATION CALLER_KEY` | `old_master32+new_master32+new_signing_seed32+EOF`，96B | `provider_record_identity_replaced HASH PUBLIC_KEY`完整行且退出0；认证源后更换调用者或响应签名方，并使用不同主密钥保存独立目标 |

`CALLER_KEY`是严格非零32B公钥的64位小写hex。路径及公开参数显式提供，帮助／模式或参数数量错误不读取秘密；各模式其余参数按下文顺序校验。`--seal-refusal`不能选择Ready或未知状态。stdin须pipe，fetch、authorize、supply及系统初始化／更新在读取输入前核对stdout为FIFO，拒绝终端及普通文件；管道类型不证明匿名性或最终接收者身份。supply-peer和supply-system的stdout须为已连接AF_UNIX SOCK_STREAM，不能以pipe代替。直接使用fetch的控制器分别处理挑战行与二进制结果，不能将整个stdout当192B响应转交应用。全部supply及系统写入入口均要求必填十进制`TIMEOUT_MS`处于1至5000ms，工具、提供方及记录为显式绝对路径；主帮助、三个supply模式的`--help-supply`、快照绑定更新的`--help-snapshot`、供给根更换的`--help-root`及系统写入的`--help-system`各保持1024B预算。supply-system在模式后精确12个参数，不接受应用另传RECORD_HASH；initialize-system和update-system在模式后分别精确8、9个参数。

服务端宿主与供钥入口的其他定长输入复用pipe_input，直接借FD读入Zeroizing缓冲；supply及系统初始化／更新的期限解析、限时输入／输出及借用标志恢复独归私有supply_io，实际fetch进程监督与回收独归provider_process/child，系统加密／解密进程另归system_credentials。短帧、超长、尾随输入明确失败。fetch先读取112B公开请求、生成和刷新挑战，再读取64B证明；证明成功后才读取32B供钥记录主密钥及EOF，并进行记录I/O。字节可提前在管道排队，这一顺序只保证尚未读取，不保证内核未收到或I/O硬期限；控制器监督原总期限。应用接收端仍保留后续管理员proof及维护后缀。

模式缺失、未知或参数数量不符返回`invalid_provider_record_arguments`，stdout为空、退出1，stderr仅按原单次非阻塞尽力写出此静态码及换行；不以帮助正文充当错误诊断。完整用法由显式`--help`及对应分帮助查询，各保持原1024B预算。诊断管道满或不可写时仍非零退出，不重试、不等待或改写stdout。

## 受信进程供钥控制器

`ProviderProcessPlan::from_hex(executable, record, record_hash, deployment, snapshot, purposes, caller_key)`只保存显式绝对路径及独立公开选择，不保留秘密、进程、文件或响应。`exchange(request112, caller_seed, master, deadline, cancelled)`消费两个32B Zeroizing输入，以一个调用方提供的绝对`Instant`截止及`AtomicBool`取消信号监督本次交换，返回Zeroizing192B响应。请求先按独立策略核对，调用者seed须派生为选定公钥；零主密钥拒绝。公开参数／路径先验，CLI按显式模式核对FIFO或已连接本地流及独立OS接收者，再读取对应定长输入与精确EOF。

每次仅启动显式受信可执行文件的一次`--fetch`，不查PATH、不继承环境或复用旧子进程；该进程及三条实际管道只归本次controller。先完整写request112，再读取唯一规范挑战行；挑战内完整112B请求必须逐字节等于原请求，包括原nonce。随后沿独立`ProviderCallPolicy`批准记录／部署／快照／用途与调用者身份，证明及master才进入child。master不会在挑战与策略通过前交给子进程，调用者seed只在controller本进程签名，不传给child。

stdout只允许精确挑战行加192B响应，stderr上限1024B，两路均用固定Zeroizing捕获并拒绝超额。读到任何非空提供方stderr立即拒绝，之后不再授权或发送秘密；两个独立流没有可承诺的全序，此检查不追溯撤销此前已经发送的数据。只有完整输入已交付、两路EOF、stderr为空、child退出0且直接子进程已回收后，才向原调用方交付响应；短帧、尾随输出、坏挑战和非零退出均明确失败。错误采用静态码，不回显提供方stderr；`provider_process_timeout`／`provider_process_cancelled`结束交换，I/O、启动、输出、挑战、退出和回收错误保持各自分类。失败不补供、不缓存、不自动重试，也不切换来源，收尾失败不交付已捕获响应。

supply入口在读取上游定长输入和EOF之前，以必填`TIMEOUT_MS`建立一次绝对截止；身份预检、输入、按需系统解密、原fetch交换、系统来源最终复核及192B输出共用该截止，不分阶段刷新。三种模式的SupplyOutput均先取得stdout的CLOEXEC复制FD，按模式核对FIFO或OS流对端，并持有至最终192B写入结束；不重新取得stdout或按名称重开端点。原stdout归launcher，结束时只关闭自有复制。stdin及诊断stderr保持借用，不关闭原FD。

读输入、写响应或报告诊断时，CLI临时修改对应FD所共享open-file-description的非阻塞模式，并在该操作返回前显式恢复，恢复错误明确拒绝，Drop仅异常兜底。恢复保留原其余标志，不承诺撤销OS因实际I/O自动产生的状态位；调用方须独占管道或流端点及其别名的使用，不能并发读写或修改标志。短长帧、等不到EOF或输出阻塞仍须在同一预算内明确失败。诊断只向stderr单次非阻塞尽力写出静态码，失败仍非零退出，不重新等待；响应写入失败可能已部分交付，不能追溯撤销。OS进程创建／回收及普通文件I/O非硬实时，外层owner仍监督完整进程寿命；API继续使用调用方传入的单截止与取消，不增加线程或后台工作。

此fetch控制器只中继有界响应，不解出或验收根；Host仍须核独立响应公钥、原nonce、用途／部署／pin，再走原快照AEAD、管理员proof和freshyes。provider_process不拥有Host或OS接收者识别；后者由下节显式peer入口组装。控制器不保护任意子孙进程或恶意受信可执行文件，路径显式且绝对不等于二进制来源或OS身份已经认证。

实际控制器接线与相应验证状态只见[进度](../../development/progress.md)。系统保管与独立当前选择采用下述同一Linux TPM来源，目标实机组合、完整OS主体／最终接收者隔离及全局退役仍待验收，不能由进程所有权、签名证明或相同机器上的摘要文件取得资格；Apple及其他设备保持已决定的保留范围。

## OS接收者校验

`--supply-peer`要求受信launcher独立选定接收者UID及PID，并持有该子进程从创建至回收的生命周期；不能从待验端点读取一组值后直接把它们当作可信期待。launcher先建立真实私有AF_UNIX SOCK_STREAM连接，再将对应端点继承为供钥CLI的stdout，另一端交给选定接收者。socketpair的凭据可能属于创建者，不能把继承socketpair当作独立接收进程连接身份的证明。

`local_peer::PeerIdentity::from_decimal(uid, pid)`只接受非空ASCII十进制：UID处于u32范围且不是保留的MAX，PID是正i32；非法为`invalid_provider_peer_identity`。CLI在读取176B输入及启动fetch之前，由`PeerIdentity::validate`取得SupplyOutput稳定FD的内核对端凭据并比对独立期待；同一FD交付及共享标志恢复遵循上节，不替换通道或回退到pipe。

TCP、pipe、普通文件、非流或未连接端点拒绝为`provider_peer_requires_stream`，对端凭据不可取得为`provider_peer_unavailable`，UID／PID不符为`provider_peer_denied`，不支持的平台为`provider_peer_unsupported`。peer模式说明沿既有`--help-supply`，不新增帮助入口。原`--supply`继续作为独立受信pipe交接，不能声称带有OS接收者保护，也不是peer失败后的兼容来源。

UID／PID是内核在connect／listen时记录的凭据快照，不是每次写入时重新识别当前读端持有者。合法进程可以转交已认证FD或转发收到的数据，本入口不能阻止；PID也不证明代码签名、可执行文件来源或永久进程身份，launcher必须控制生命周期以免把复用的数值当成原接收者。该校验不替代密码学caller证明、提供方响应验签、Host授权、主密钥／caller seed系统保管或独立最新选择权威，亦不完成完整OS隔离。

当前实际参考限macOS；Linux有明确平台分支但尚无真机运行证据，其他Unix拒绝unsupported，不由Unix编译条件推导全平台支持。实际成功、拒绝、期限、故障收尾及平台结果统一见进度，不沿用pipe旅程作为peer验收。

## 系统托管与独立当前选择

Linux入口`--supply-system`把系统保管和当前记录选择合在同一独立TPM凭据中，不建立第二套authority协议。受信launcher独立固定systemd-creds、系统密文、凭据名、provider／record路径及原公开策略，不接受应用任选高权限helper。服务以独立euid拥有此系统密文，必须与RECIPIENT_UID不同，相同在系统来源读取／输入之前明确`provider_peer_owner_conflict`；应用账号不能读写该来源，应用备份／回退集合不含它。euid、私有mode和文件检查是必要条件，部署方仍须保证父目录、ACL、工具来源及TPM访问政策。

`system_credentials::SystemCredentialPlan::new(helper, encrypted, name)`校验并保存显式绝对路径及非空ASCII字母／数字／下划线／点／连字符组成、最多255B且非`.`／`..`的凭据名，并用helper.is_file核对工具文件元数据，不执行工具或读取凭据内容。`load(deadline, cancelled)`在Linux先no-follow打开当前euid所有、mode精确0700的父目录，再以目录FD相对打开最终no-follow、regular、单硬链接、当前euid所有且无组／其他权限的文件，读取非空且最多64KiB密文。祖先目录与ACL仍属部署信任。只接收官方v262.2定义的四种TPM-only格式：`TPM2_HMAC`、`TPM2_HMAC_WITH_PK`及各自`PINNED_SRK`变体；格式标识检查只筛选模式，完整认证和解密仍归systemd-creds，不自行实现TPM或AEAD。

参考工具为官方systemd-creds v262.2；生产调用清空环境、不查PATH、不交互，使用`--no-ask-password --refuse-null --quiet --no-pager --name=CREDENTIAL_NAME decrypt - -`，密文走stdin，解密结果仅走自有匿名本地通道。`--refuse-null`从systemd259提供，低版本、不支持选项、无TPM、政策拒绝或工具失败明确拒绝，不降级host-only／null、不回退原始pipe供根。成功必须精确96B：caller_seed32＋master32＋当前record_hash32；两钥非零且不同、摘要非零。`ProviderKeys::into_parts`消费该供给，各秘密独立Zeroizing；没有明文文件、秘密argv／环境、缓存补供或自动重试。

系统解密进程与匿名通道由system_credentials/process独占，stdout只接受精确96B，stderr须为空；仅完整密文已写、输出／诊断EOF、退出0及直接子进程已回收后交付ProviderKeys。固定Zeroizing捕获有界探测多一字节；非空诊断、短长输出、取消、超时、I/O或回收失败均拒绝，不回显诊断。路径／名字／文件／格式分别保留`invalid_system_credentials_path`、`invalid_system_credentials_name`、`invalid_system_credentials_file`、`system_credentials_encryption`；缺失、权限、不可用、输出、期限、取消和收尾各用`system_credentials_missing`／`permissions`／`unavailable`／`output`／`timeout`／`cancelled`／`cleanup`分类，96B内容不符为`invalid_system_credentials`。systemd没有稳定的逐原因退出协议，不能把其非零退出伪造为认证Locked／Missing状态。

此模式先解析期限和接收者期待，固定输出FD并校验OS对端／owner，再用`ProviderProcessPlan::validate_inputs(executable, record, deployment, snapshot, purposes, caller_key)`先验公开策略及共享路径规则，随后校验SystemCredentialPlan的路径和凭据名，才从stdin接受112B原请求和EOF。validate_inputs复用原ProviderRecordPlan及路径校验，不读取记录或供钥。调用者不能另传RECORD_HASH或两份秘密；load成功后使用系统选定摘要构造完整ProviderProcessPlan，继续核对独立选择。current记录摘要只从上述独立认证系统凭据取得，沿原记录完整认证绑定快照、部署、用途和caller；响应继续复用原nonce／192B签名和Host校验，不新增当前选择签名协议。`CurrentSelection`不能公开直接构造，保留所选记录摘要与原系统密文SHA-256观测；最终写任何响应前，`verify_current`按同一文件规则重读原路径并恒时核对整份密文摘要。变化明确`system_credentials_changed`，不二次解密、不重试或接受新旧混合供给。

当前选择的独立性来自应用账号不能改写且不随应用备份回退的系统来源，SHA-256只用于本次前后观测，不能由其自证全局最新。可信保管方通过下述[显式系统写入](#系统凭据初始化与更新)初始化或变更来源，并管理旧来源及恢复政策；`--supply-system`本身只消费，不自动初始化、更新、从应用文件重建或回滚来源。authority自身／整机回退、TPM政策和恢复根的失效、已经交付根撤销及合法进程转交FD／数据均未解决；最终观测之后的变更也不撤回已写响应。

公开SystemCredentialPlan::load及CurrentSelection::verify_current仅Linux可用，其他Unix明确`system_credentials_unsupported`；CLI仍先执行参数／peer／owner先验，可能先返回对应错误，非Unix主入口为`provider_record_unsupported`。当前macOS无Linux TPM环境，私有合成工具夹具只验证解析／进程／期限／拒绝和所有权，不能写成系统托管、TPM解密或Linux实机通过。Apple Keychain 成功供钥及其他设备仍待验证。验证结果统一见[进度](../../development/progress.md)。

官方依据：[systemd v262.2发布](https://github.com/systemd/systemd/releases/tag/v262.2)、[systemd-creds手册](https://www.freedesktop.org/software/systemd/man/latest/systemd-creds.html)、[v262.2手册源码](https://github.com/systemd/systemd/blob/v262.2/man/systemd-creds.xml)、[系统与服务凭据说明](https://systemd.io/CREDENTIALS/)、[v262.2格式标识定义](https://github.com/systemd/systemd/blob/v262.2/src/shared/creds-util.h)。手册定义TPM密钥、AES256-GCM、凭据名和非交互／refuse-null语义；固定源码限定本实现允许的四类读取格式及下述更窄写入政策，不将官方能力名称当作本项目目标环境验收。

## 系统凭据初始化与更新

`SystemCredentialPlan::prepare_initial(record_path, record_hash, deployment, pcrs)`和`prepare_update(record_path, record_hash, deployment, pcrs, old_credential_hash)`返回`SystemCredentialWritePlan<'_>`，只保存公开选择并借用原系统来源计划，不保留秘密或文件。update先校验独立旧摘要为非零32B小写hex，非法为`invalid_system_credentials_hash`；随后两入口共用绝对record路径、原record hash／部署及PCR校验。`PCRS`必须为非空ASCII规范十进制索引，范围0至23，严格递增且以`+`连接；空项、空白、前导零、重复、降序及越界均为`invalid_system_credentials_pcrs`。PCR政策由部署方明确选择，不设置可能不适合目标机器的默认值。

`SystemCredentialWritePlan::store(caller_seed, master, deadline, cancelled)`消费两个Zeroizing32B秘密，复用一个绝对`Instant`及`AtomicBool`。内部仅组装caller seed32＋master32＋所选record hash32的96B帧；拒绝零钥、角色复用及非法帧。私有`provider_record::verify_supply`先沿原私有文件规则、独立外部hash、AEAD和完整规范认证所选record，核对实际caller公钥，并拒绝已知caller seed与master、响应seed或供给根复用。失败不接触系统目标；认证不导出供给根、响应seed或192B响应，管理输入无需重新供应这些秘密。

记录认证的lease结束后，系统写入才打开目标，按各自角色打开并比较系统密文与record的实际父目录，要求分离，再取得目标目录的非阻塞lease，贯穿读取、helper、安装或确认。系统父目录须当前euid所有且mode精确0700，record沿原私有euid权限规则；系统密文沿原no-follow、regular、单硬链接及私有权限规则，非空且至多64KiB。目标实际目录相同为`invalid_system_credentials_file`，占用为`system_credentials_busy`。目录与文件操作、临时项所有权和同步安装只由原`private_file::Target`承担，不增加第二套文件发布实现。

已有目标先按原四类TPM-only读取筛选，并由官方helper完整解密认证。只有完整96B与本次输入恒时相同，且现有密文满足本次严格PCR写入政策，才同步原文件／目录并返回原密文摘要，保持字节、inode和mtime；这一确认先于旧摘要比较，用于安装后丢回执的同参数确认。相同96B但政策不同不能直接确认。initial遇到其他已认证内容为`system_credentials_exists`；update须当前整份密文SHA-256匹配独立`OLD_CREDENTIAL_HASH`才替换，不符为`system_credentials_changed`；缺失则为`system_credentials_missing`，不自动创建。

新候选由显式受信systemd-creds生成，清空环境、工作目录`/`，命令固定为`--no-ask-password --quiet --no-pager --name=NAME --with-key=tpm2 --tpm2-device=auto --tpm2-pcrs=PCRS encrypt - -`。只向其stdin写96B，不使用`--with-key=auto`或host-only／null回退。stdout采用Zeroizing捕获并限制为64KiB，额外探一字节；stderr须为空，完整输出／EOF／退出0及直接child回收后才接受，期限和取消沿原process监督，不回显诊断。

生成候选及已有同内容确认只接受v262.2的literal PCR、TPM-only pinned-SRK标识`d4062dfb71ad4c86804b40ef1180f1fc`。公开封头须声明AES256-GCM key32／block1／IV12／tag16、零IV对齐padding、精确所选PCR mask及SHA-256 bank（`0x000b`）；不符为`system_credentials_policy`。这只是写入模式与公开政策筛选，完整TPM／AEAD认证仍归官方helper。候选还须沿原`--refuse-null … decrypt - -`解密为精确且合法的96B，帧非法仍为`invalid_system_credentials`；合法帧与原输入恒时不符为`system_credentials_integrity`。通过后才由原Target创建或替换密文；候选文件fsync结束后、create-only链接或原子rename之前再次复核原deadline及cancelled，不刷新期限。此时取消／到期只清理本次候选并保留原目标；发布已经尝试后的错误仍沿原未知语义，不自动回滚。原消费入口仍接受四类TPM-only标识，不将严格新写入政策误用成旧来源读取限制。

API成功返回`SystemCredentialReceipt { credential_hash, record_hash }`，分别为已安装完整系统密文SHA-256及独立选定记录摘要。CLI的initial／update分别在mode后精确8／9参数，公开计划先验后才预检FIFO stdout、精确读取caller seed32＋master32＋EOF共64B。必填1至5000ms期限在输入前建立，并覆盖输入、helper、安装／确认和公开回执，不分阶段刷新；回执沿同一CLOEXEC复制FD写出，借用及标志恢复沿原supply_io。只有完整`system_credentials_stored CREDENTIAL_HASH RECORD_HASH`行且退出0才确认；原Target保留安装阶段及清理错误，同内容同步确认失败、安装后截止／取消或回执失败明确`system_credentials_unknown`。未知须相同选择与秘密显式确认，不推断未生效、不自动重试或回滚。OS创建／回收及普通文件I/O不承诺硬实时。

公开计划可在Unix完成参数校验，实际`store`仅Linux支持；其他Unix为`system_credentials_unsupported`。CLI在公开计划校验后、stdout预检及秘密读取前拒绝不支持平台。macOS私有工具夹具只能验证协议和拒绝边界，不是公开写入成功、TPM或目标Linux实机证据。部署方仍拥有helper／祖先目录／ACL、独立服务账号、PCR测量政策及目标TPM实机验收；不因本入口存在而取得这些资格。

写入或更新系统来源不授予Host能力，不撤回已交付根，不建立authority自身防回退或独立全局当前权威，也不自动完成Recovery保管。正常四用途与Recovery记录仍隔离；同一TPM政策下的密文备份不能代替独立可用的恢复通道。部署方须预先独立保管合法备用Recovery、对应根和最新摘要，全部合法恢复通道不可用时明确拒绝，不建立空库、重置密钥或绕过解密。

## 调用者证明与独立选择

应用公开请求112B保持`EKDYSREQ`8B、purpose1B、零保留7B、快照pin32B、部署binding32B和应用nonce32B。供钥挑战240B依次为`EKDYSCAL`8B、零保留8B、记录hash32B、部署ID16B、完整应用请求112B、提供方随机nonce32B、调用者公钥32B。

调用者以独立`ProviderCallPolicy`核对记录hash、部署、快照pin及允许用途，拒绝零挑战nonce；这些期待不得从挑战学习。调用者seed派生公钥须匹配挑战公钥，随后以Ed25519签署专用域`b"Ekdys provider caller proof\0\x01"`加完整240B挑战，输出64B证明。证明绑定两端nonce和完整请求；不提供任意内容签名入口。

`ProviderCallPlan`生成`PendingProviderCall`，其证明校验消费自身并只在成功后产生`AuthorizedProviderCall`。`respond`只接收记录路径、供钥记录主密钥及消费式授权对象，不保留裸请求签发旁路。供钥CLI的CALLER_KEY即使被改成另一公钥，认证记录仍再次核对真正绑定的调用者，错绑定明确`provider_record_caller_denied`；记录自己的部署、快照pin和用途也须匹配。之后才按认证记录状态产生原192B签名响应：Ready含认证供给根及快照pin，Locked／Missing／Unavailable均将响应根和摘要置零。拒绝记录本身的非零快照pin仍须完整匹配本次请求，不能因响应摘要为零跳过选择校验。应用仍按独立提供方公钥和原单次请求验证，供钥不授予Host许可。

拒绝记录由可信选择方独立选定，其状态只代表提供方对该选择的政策。创建或选用Locked记录不锁定已打开数据库，不撤回已交付根、连接或Host许可；Missing／Unavailable不证明OS文件、设备或系统服务的实际状态。旧Ready记录、相应主密钥及合法调用者证明仍可能供钥，拒绝记录不发布全局当前选择或撤销旧记录。

调用者公钥或零seed非法为`invalid_provider_call_key`，非规范挑战为`invalid_provider_call_challenge`；独立选择／用途或零nonce不符为`provider_call_selection`，seed派生公钥不符为`provider_call_identity`，证明失败为`provider_call_signature`，随机失败为`provider_call_random`。原应用请求错误保留既有分类。证明认证密码学身份及精确用途选择，不等同OS账号／进程身份、最终接收者隔离或在线管理员证明。

## 文件、错误与恢复

记录使用专用`ProviderRecord`角色，沿私有目录／euid／regular／单硬链接／no-follow及非阻塞目录lease规则。只创建或在供钥记录主密钥认证后完整规范明文相同时同步确认，保持原字节／inode／mtime；第三内容拒绝。Target只记录已取得的lease，销毁时显式unlock再关闭原FD，未持锁对象不解锁；解锁失败由File关闭兜底，不保证任意文件系统故障下即时释放。

安装／同步或回执失败为`provider_record_unknown`，须持相同输入显式确认；不能推断未生效。fetch不修改记录，错误证明在供钥记录主密钥读取及记录I/O前拒绝；错误主密钥、记录摘要、结构和选择明确失败，不缓存根、不补供、不自动重试或初始化替代记录。响应输出失败可能已交付部分或全部数据，不能追溯撤销已交付根、连接或Host许可。

## 主密钥更换

公开参数先验，零主密钥或旧新相同为`provider_record_key_invalid`／`provider_record_key_unchanged`，先于记录I/O。source→destination取得实际分离的双非阻塞lease，源先外部hash再AEAD及规范认证；新供钥记录主密钥复用响应seed或Ready供给根仍为`provider_record_key_reuse`。不导出内部seed／根，不要求再次提供它们，拒绝记录也不要求供给根。

完整160B明文、显式状态及调用者／响应公钥保持，仅用新供钥记录主密钥重封装独立目标。已有目标须在新主密钥下认证全部相同内容后同步确认，原身份保持；第三目标拒绝，源保持，unknown须同参确认。新记录摘要必须由调用者和保管方独立重新批准，不能沿用旧记录的证明或从新挑战学习期待。操作不发布全局current、不撤销旧主密钥或旧源；它们加合法调用者证明仍能得到原状态，旧Ready仍能供给相同根。

## 绑定快照更新

启动快照在更新配置／状态期待、存储选择或外层保护后会产生新的整文件摘要；供钥记录须显式改绑该摘要，避免重新导出或供应原供给根和响应签名seed。`ProviderSnapshotPlan::from_hex(source_hash, deployment, new_snapshot)`只保存独立选定的源记录摘要、部署及非零新快照摘要，不持有秘密；`store(source, &old_master, destination, new_master)`完整认证源后，仅更换绑定快照摘要及外层主密钥。部署、用途、Ready／三种拒绝状态、caller和响应签名身份、供给根均保持，拒绝记录仍不含供给根。

公开参数先验，新快照摘要为零或格式不符明确`invalid_provider_record_snapshot`。旧／新主密钥为零或相同，分别在文件I/O前明确`provider_record_key_invalid`／`provider_record_key_unchanged`。源完整认证后，新主密钥不得复用原响应签名seed或Ready根，明确`provider_record_key_reuse`；上述角色校验通过后，新快照摘要与原绑定相同才明确`provider_record_snapshot_unchanged`。无论Ready、拒绝状态或Recovery用途，都不将同快照请求降为普通重封装。

`--update-snapshot SOURCE SOURCE_HASH DEPLOYMENT DESTINATION SNAPSHOT_HASH`在模式后精确5个参数，stdin仅接旧／新主密钥共64B及EOF；专用`--help-snapshot`说明此入口，主帮助只保留导航，两者各不超过1024B。转换沿原transfer／read／open／retain：源和目标实际目录分离、固定source→destination非阻塞lease，先外部整文件摘要再AEAD及规范认证；独立目标只创建或完整认证相同预期内容后同步确认，第三内容拒绝。源不修改，不另造writer或current事务；安装、同步或回执未知仍为`provider_record_unknown`，须同参数显式确认，不自动重试、覆盖或回滚。

新快照摘要只是受信调用方明确批准的绑定，转换不读取目标启动快照，也不证明新旧内层秘密相同；只应在该快照仍由保留的供给根解锁时使用。若Startup或Recovery快照的外层解锁根已经改变，须用下述[供给根更换](#供给根更换)同时绑定新根和新快照，不能仅更新摘要。成功回执给出新记录摘要及原响应公钥，调用方和系统保管方须独立交接新记录／快照选择；系统模式的独立当前记录摘要仍由其TPM凭据明确提供。此操作不自动发布当前选择，不撤销旧记录／主密钥或已交付根，不授予Host许可或关闭平台保管验收。

## 供给根更换

`ProviderRootPlan::from_hex(source_hash, deployment_id, snapshot_hash)`只保存独立选定的源记录摘要、部署及非零新快照摘要；`store(source, &old_master, destination, new_master, new_root)`消费两个Zeroizing32B新秘密，完整认证Ready源后，同时替换供给根、绑定快照摘要及外层记录主密钥。部署、正常／Recovery用途和调用者／响应签名身份保持；不重新供应或导出原根和响应seed。三个拒绝状态没有可更换的供给根，明确`provider_record_root_unavailable`，不能通过此入口改成Ready。

公开参数先验。文件I/O前依序检查旧／新主密钥非零、主密钥不同、新根非零，以及新根不能复用任一主密钥，分别明确`provider_record_key_invalid`、`provider_record_key_unchanged`或`provider_record_key_reuse`。随后沿原transfer取得实际分离的source→destination双非阻塞lease，先外部整文件摘要再AEAD及完整规范认证源；新主密钥不能复用源响应seed或Ready旧根。以上检查通过后才核Ready状态，再拒绝新根复用响应seed；本入口还分别把已知新根和新主密钥作为Ed25519 seed候选派生公钥，与认证源的caller公钥比较，相等明确`provider_record_key_reuse`。随后才检查原根未变和快照摘要未变，分别明确`provider_record_root_unchanged`及`provider_record_snapshot_unchanged`。候选公钥比对只覆盖本次提供的两个32B值是否被用作已绑定caller的seed，不证明任意密钥独立性；非零和角色判异也不证明根的随机性或保管方独立。

`--replace-root SOURCE SOURCE_HASH DEPLOYMENT DESTINATION SNAPSHOT_HASH`在模式后精确5个参数，stdin只接旧主密钥32B＋新主密钥32B＋新供给根32B＋EOF，共96B；专用`--help-root`说明完整入口，主帮助只导航。目标复用唯一retain：只创建，或在新主密钥下认证全部预期内容相同后同步确认并保留原字节／inode／mtime；第三内容拒绝。源保持不变，安装、同步或回执未知仍为`provider_record_unknown`，须相同输入显式确认，不自动重试、覆盖或回滚，不新增writer或当前选择事务。

转换只认证供钥记录，不读取新快照或证明新根能解锁该快照。可信操作方须先取得配对的新快照及其独立摘要，经真实Startup／Recovery接收端重新供钥、验签和快照AEAD验证后，再显式交接新记录与快照选择；响应公钥保持原独立信任，调用者须重新批准新记录摘要，系统当前选择仍由原显式系统凭据更新负责。此入口不更换快照内授权钥、存储根或数据库DEK，不撤回已经交付的根、旧记录／快照或其他副本，也不使已泄露内层数据重新保密；完整泄露处置和全局退役仍按各owner及目标部署验收。

## 供钥身份更换

`ProviderIdentityPlan::from_hex(SOURCE_HASH, DEPLOYMENT, CALLER_KEY)`只解析独立选定的源摘要、部署和目标调用者公钥，不持有秘密。`store(source, &old_master, destination, new_master, new_signing_seed)`完整认证源后，仅替换调用者公钥和响应签名seed，以不同的主密钥保留独立目标；至少一个公钥必须实际改变。部署、快照pin、用途、显式状态及供给根保持，拒绝记录仍无供给根。调用者不变时使用原公钥，签名方不变时显式供应原seed；该接口不导出旧seed或根。

公开参数先验；新seed为零在文件I/O前明确`provider_record_key_invalid`。旧／新主密钥为零或相同，分别在文件I/O前明确`provider_record_key_invalid`／`provider_record_key_unchanged`。随后固定取得source→destination两个非阻塞lease，实际目录必须分离；源先核外部整文件摘要，再AEAD和完整规范认证。新主密钥不能复用源响应seed或Ready根，新seed不能复用旧主密钥、新主密钥或Ready根；新调用者公钥不能等于旧响应公钥，新响应公钥不能等于旧调用者公钥，两新公钥也不能相同，均明确`provider_record_key_reuse`。只有以上校验全部通过后，两公钥同时未变才明确`provider_record_identity_unchanged`。此接口未接收调用者seed，校验不涵盖该seed与主密钥／根的关系。

目标沿与主密钥更换相同的唯一read／open／retain路径：只创建，或在新主密钥下认证全部预期内容相同后同步确认并保持原字节／inode／mtime；第三内容拒绝。源不修改或删除，安装／同步／回执未知均为`provider_record_unknown`，须持相同输入显式确认，不自动重试、覆盖或回滚。成功回执同时给出新记录摘要与响应签名公钥；调用者和接收端须分别独立批准新摘要及新响应信任，不能从挑战或回执自身学习可信期待。

调用者seed泄露时须替换调用者身份；响应seed泄露时须替换响应身份；两者均泄露则两者均须替换。原供钥记录主密钥及供给根的泄露不能仅靠身份交接解决：旧记录和相应合法凭据仍可能供钥，已经交付的根、打开的数据库及Host许可不因此撤回。此入口不发布全局当前选择、不撤销旧身份或根，也不证明OS主体认证、系统保管、最终接收者隔离或完整泄露处置。

响应签名seed也在加密记录中。只有独立选定且完整认证的拒绝记录才能签出Locked／Missing／Unavailable；真正供钥记录主密钥缺失／错误、记录文件缺失／损坏或认证／选择失败时，后端仍以明确静态错误退出，不返回认证拒绝响应。不得捕获这些错误并伪造Missing等状态，控制器须终止依赖操作，不能以旧RAM根补供。

进程读取秘密前禁止普通Unix core dump，自有秘密缓冲沿Zeroizing清理；不承诺ring内部私钥副本、系统诊断、交换区及休眠全部擦除。一次操作后退出，无守护进程、后台轮询、常驻线程／FD或逐消息处理，自有版本保持0.1.1。Linux系统托管／独立当前选择尚待目标验收，完整OS主体与最终接收者隔离、authority自身防回退及全局旧副本退役仍未完成；恢复授权及已泄露根处置须分别验收。独立期待批准不阻止整套文件与全部保管来源一起回退，不取得Windows或其他设备资格。
