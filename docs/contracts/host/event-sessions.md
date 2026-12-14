# 服务端宿主：加密传输与会话

[统一账号](../../product/accounts.md)规定认证入口为server本地CLI与ekdys-cli，其他未准入连接拒绝，GUI通过CLI获取客户端能力，游客使用安装端公开功能。当前协议适用于原生合成参考客户端；正式账号／设备准入仍待M4，当前网络会话API不构成安装客户端证明。本地管理员账号会话、退出及凭据变更失效另见[账号契约](accounts.md#本地账号会话)，不借此替换本文件合成引导会话或授予server管理权限。

## 仅API入口与浏览器请求拒绝

服务端提供有限API：`GET /health`、`POST /session`、`POST /logout`与认证WSS `/ws`。未知资源返回JSON 404，不重定向登录；通路使用正常验证证书的TLS1.3、精确Host及有界HTTP预算。

所有路由在读取登录正文、消费登录限流或修改会话／WS注册之前，拒绝任意Origin、任意`Sec-Fetch-*`及CORS预检请求标头，返回403；即使值为空、`null`或自称same-origin仍拒绝。标准浏览器fetch／导航／WebSocket不通过该入口，服务端不提供CORS允许响应。原生调用不发送这些浏览器标头；伪造相同标头同样拒绝，失败不能撤销既有会话或消耗其原绝对期限。畸形HTTP仍由原严格解析先拒绝。

请求头拒绝不证明无上述标头的请求来自获准CLI；受保护API仍校验凭据、会话、授权与预算。Cookie只是原生合成参考的会话载体；M4需交付正式认证、客户端证明与会话载体。GUI负责原生图形交互，认证和连接由受信CLI持有。

会话验证范围包括第一方合成数据、IPv4 回环、单进程短期会话与受信本地管理。安装客户端、正式账号、系统保管及持久撤销按各自入口验证。 [会话验证](../../development/m1/events.md#登录正文边界与会话契约评审)

2026-11-06新增原Engine可选SQLCipher接线及存储逐项管理契约，本批原生及默认完整回归通过，范围与证据见[存储记录](../../development/m2/storage.md#验证状态与剩余边界)；此前结果保留原身份。原Engine只接收已认证DataKey，外部根／封套／独立期待仍由受信提供方保管，详见[存储契约](storage.md#原engine的受信rust接线)。

2026-11-08 SDK／认证WSS公开数据调用增量已完成 **Reviewed（受限实现范围）**，与[存储增量评审](storage.md)同限本机macOS／Unix/sqlcipher、精确准入第一方包、两个固定主体及原受信管理通路；唯一格式、授权及COMMIT／未知语义见[插件选择的公开数据调用](storage.md#插件选择的公开数据调用)，实际验证状态见[存储记录](../../development/m2/storage.md#插件选择的数据调用增量)。

同日新增独立持久事件日志的publish／lookup，增量状态同为 **Reviewed（上述受限范围）**；唯一封套、去重作用域及回执定义见[持久事件发布与查询](storage.md#持久事件发布与查询)，实现及本机验证边界见[持久事件增量](../../development/m2/storage.md#持久事件发布与查询增量)。found回执按严格校验后的原始payload字段字节预算接收，跨语言数值重新格式化不能扩大或错误替代该预算。该确认不表示普通事件state／view持久化、扩展入队或持久投递，平台、独立保管与长期资格不因本机评审扩大。

同日新增公开请求入队前期限及借用取消接线，增量已完成 **Reviewed（上述受限范围）**，实际回归及评审见[进度](../../development/progress.md)的E-REQUEST-LIFECYCLE-01和E-EVENT-RECOVERY-LOAD-01；唯一共用停止条件、错误顺序与提交边界见[公开请求寿命与取消](events.md#公开请求寿命与取消)，不扩展后台任务、其他平台或完整隔离资格。

独立 `ekdys-server` 的 `--serve-config` 绑定单个 RFC 1918 私网 IPv4，省略指定地址时由系统路由选择。`--serve` 的内部监督和受限启动使用 IPv4 回环。HTTPS 与 WSS 共享一个端口，只接受 TLS 1.3。部署提供证书链和私钥，客户端验证 CA、有效期及所选名称或 IP SAN。TLS 在受信服务进程终止，服务器和获准处理器可见它们处理的应用正文。 [启动配置](../../development/local-servers.md#标准服务端启动配置)

监听owner独占非阻塞listener及连接线程集合。Unix无待接连接时等待listener可读事件；等待上限仅用于停机复核，不是新连接的最小等待，也不刷新握手／HTTP／会话期限。就绪提示之后仍由原非阻塞accept判断，EINTR回到原停机检查，等待错误关闭listener并显式join连接。其他平台保持其现有有界适配，不能从Unix通过外推资格。并发上限8及每秒8次准入保持，超额连接直接关闭，不建立等待队列；已认证连接仍沿原owner收发，释放槽位后新合法连接可重新准入。限流不保证持续攻击下新连接的公平性或公网抗DDoS能力。

认证 WebSocket 的连接 owner 持有 TLS 套接字、出站队列接收端与就绪通知。Unix 使用非阻塞通知描述符，Windows 将 Mio 唤醒器与 TCP 注册到同一个等待器。队列发送端只发布可读信号，消息及断开状态仍由原接收端读取。Windows 套接字使用非阻塞读写。两端的就绪事件只提示复核，原连接取消、绝对期限和有界队列规则共同适用。

二进制入口在任何秘密读取、worker或listener之前关闭本机进程转储。Unix把`RLIMIT_CORE`软／硬限额设置并复核为零，保留固定错误`process_core_dump_unavailable`；Windows 设置并复核 WER 不含堆数据和崩溃／挂起快照标志，失败返回`process_dump_protection_unavailable`。入口按平台保持失败关闭，宿主入口复用同一执行层适配。此控制不覆盖管理员特权捕获、外部调试或已交付数据；限制与系统诊断边界见[数据保护](../../security/data-protection.md)。TLS原始私钥文件缓冲由`Zeroizing`保证解析成功和失败路径释放时防优化擦除，解析后密钥继续由原TLS配置持有；不承诺全部运行时内存或系统持久副本均已擦除。

Unix启动入口先检查模式和路径参数，再解析 `EKDYS_SERVER_PORT`；正常启动接收 `--serve [--authorization-state STATE_FILE EXPECTED_STATE_HASH] CERT_PEM KEY_PEM CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_CONFIGURATION_HASH WORKER_EXECUTABLE APP_PACKAGE [EXTENSION_PACKAGE]`，其中状态选项必须紧跟模式，是否必需由下文签名`authorizationState`字段决定，不能由操作者省略来绕过；包目录由操作者显式提供，不使用编译时源码目录或固定安装位置。无`--serve`的旧路径形式及缺少检查点的旧接口明确usage拒绝，可选扩展及包准入规则见[事件契约](events.md)。仅变量未设置时默认0，0表示由OS分配回环端口，显式值按Rust u16整数解析且不能溢出。非法编码、空值、非数字或越界明确返回 `invalid_port`，不回显值、不静默转为0；错误发生在读取凭据、请求能力同意及初始化应用worker之前。配置修正后由新的启动流程重新验证，不缓存前次值。端口语法有效不表示可绑定、证书可信或服务已经就绪，绑定结果仍由网络适配报告。

`--check-config [--authorization-state STATE_FILE EXPECTED_STATE_HASH] CERT_PEM KEY_PEM CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_CONFIGURATION_HASH [--packages APP [EXT]]`提供启动配置预检，复用正常启动同一条端口→外部公钥及当前配置预期摘要→独立检查点就绪核对→签名与摘要核对及主体绑定→`Config::load`路径，执行相同的文件类型/大小/私有权限、签名、管理员/业务凭据形状和TLS解析/证书私钥配对检查。不带`--packages`时成功向stdout写入并刷新`config_ok`一行后退出0；显式提供包目录时，继续完成[组合预检](package-admission.md#冷换包前的组合预检)，仅构造本次临时未授权Host，通过输出`packages_ok`。错误沿原静态码和退出1，不回显路径、端口、凭据或密钥；成功输出失败仍返回`control_io`和退出1。公开政策且显式易失授权的预检不读取stdin；机密政策或持久整体锁按下节通过匿名pipe供钥并完整认证解密。持久锁预检也须暂时取得独占状态目录lease，服务存活占用时明确`authorization_state_busy`。两种预检均不请求或授予能力、不创建Engine、不执行worker、不建立listener或后台线程；不带包选项时也不加载插件或创建Host。它不需要worker参数，不验证worker、客户端证书信任/期限/主机名、端口可绑定、设备资源预算或目标部署资格。预检与正式启动是两次独立读取，预检成功不冻结后续文件，不保存许可或可复用的成功标记。

独立`--help`输出主要调用方式与专门帮助入口；`--help-startup`列出加密启动凭据的封装、期待更新、重封装及恢复调用和精确供钥帧。两者均退出0，不解析环境变量或读取文件。错误参数数量、正常启动/预检/初始化/发布/对账/恢复缺少或多出参数和未知首个`--`选项在环境及文件访问前以usage失败；正常启动必须显式选择`--serve`，不猜测位置参数的用途。帮助输出失败同样明确返回`control_io`。这些模式仅属于现有Unix入口，不增加HTTP管理路由或其他平台支持。

### 受保护的启动凭据交接

持久模式可明确选择受保护的启动凭据来源：`--serve --startup-provider PROVIDER_KEY --startup-credentials CREDENTIALS CREDENTIALS_HASH DEPLOYMENT_ID STATE CERT KEY CONFIG CHECKPOINT WORKER APP [EXTENSION]`；预检为`--check-config --startup-provider PROVIDER_KEY --startup-credentials CREDENTIALS CREDENTIALS_HASH DEPLOYMENT_ID STATE CERT KEY CONFIG CHECKPOINT [--packages APP [EXT]]`。该来源不再附带手工ROOT／CONFIG_HASH／STATE_HASH参数；混合参数明确usage拒绝。原手工受信注入仍是独立调用方式，启动快照错误不向它回退。两种来源在私有app/startup组装后共用同一签名／检查点／授权状态及TLS准备路径，不引入另一套授权权威。

`CREDENTIALS_HASH`是外部独立保管的完整文件ASCII密文SHA-256，严格64位小写hex；`DEPLOYMENT_ID`为外部指定的非零16B机器标识，严格32位小写hex，不是秘密或认证凭据。先检查参数／端口、引用语法、启动快照目录分别与状态／配置／检查点实际目录分离及原状态位置规则，比较dev／ino并拒绝最终symlink；配置与检查点之间仍在原加载入口核验分离。然后输出并刷新`startup_provider_required`，随后刷新本次挑战，由受信调用方经原始stdin pipe FD交付下述192B、Startup用途的签名响应。提供方current pin必须与独立CREDENTIALS_HASH一致；正常启动精确读取一帧，不预读随后管理员proof／控制输入，预检要求随后的EOF。短／长帧明确拒绝，不保留裸32B解锁钥兼容或错误后回退。接收端只核对FIFO类型，不能据此认证调用者或区分匿名／命名FIFO；调用方须保证受信匿名管道来源。

全部受保护来源读取须显式使用`MODE --startup-provider PROVIDER_KEY ...`，flag只能紧跟模式；公钥是独立保管的32B Ed25519公开信任锚，严格64位小写hex且非零，不能从响应、待解锁快照或本机current文件学习。缺失为`startup_provider_trust_required`，非法为`invalid_startup_provider_key`；重复／错位或不相关命令提供该flag为`startup_provider_unexpected`。初次seal和独立手工供根仍是各自显式能力，不能因受保护供给失败而回退。

每次读取前，原owner使用系统随机源生成新的32B挑战，并向stdout完整刷新`startup_provider_request <224位小写hex>`。公开112B请求为`EKDYSREQ8／purpose1／zero7／expectedpin32／deploymentbinding32／nonce32`，绑定沿原部署SHA256计算；它只描述请求，不是身份或当前权威。提供方须以自己独立选定的部署／用途／pin核对，不从请求采纳期待；正常启动和存储仍先输出各自原required提示，离线维护／恢复也必须等待挑战再响应。请求不是秘密；旧nonce-only输出格式已删除，输出失败则不读取响应，不自动重试。随机失败为`startup_provider_random`。请求只消费一次，运行期存储每次冷解锁重新生成，不缓存挑战或根。

[加密文件供钥后端](provider-record.md)提供独立单次进程的记录封存、签发与显式外层主密钥重封装，供钥记录主密钥只从受信管道输入。记录绑定一个调用者公钥及用途上限；提供方另生成240B新挑战，调用者以自己独立选定的记录摘要／部署／快照／用途批准，消费式证明验证后才读取主密钥与记录，记录认证后再次核对绑定调用者。挑战及64B证明只在受信控制器与供钥进程之间使用，不改变宿主112B／192B交接格式。记录必填Ready或三种拒绝状态；拒绝记录没有供给根，仍完整认证本次调用者与精确选择后，沿同一192B协议签出零摘要／零根的拒绝。重封装保持状态、调用者、用途与签名方，Ready的供给根亦保持，旧记录仍可使用。主密钥或记录实际不可认证时仍静态失败，无权伪造Missing；已认证拒绝只代表选定提供方政策，不证明OS钥库状态。该密码学调用者边界不认证最终收件进程的OS身份，也不建立系统主密钥保管或独立全局当前权威；原宿主proof／freshyes及Host授权保持。

显式[OS接收者校验](provider-record.md#os接收者校验)由`--supply-peer`在供钥CLI输出侧执行：按独立UID／PID核对已连接本地流，先于输入与fetch，再沿同一FD交付192B。内核凭据只是连接建立时的快照，不阻止合法持有者转交FD或转发响应；不能把该校验推导为宿主原stdin的OS身份认证、完整隔离、系统密钥保管或全局当前权威。宿主仍按本节FIFO／签名／nonce及原授权链验证。平台与实际旅程以供钥契约和进度为准。

Linux`--supply-system`把[系统托管及独立当前选择](provider-record.md#系统托管与独立当前选择)合到同一独立服务账号的TPM-only凭据，stdin只接112B请求；caller seed／主密钥／当前记录摘要不由应用交付，来源也不随应用备份回退。受信launcher固定工具、路径和策略，原记录绑定和nonce签名继续生效；交付前同规则重读原系统密文，变化拒绝。该接线仍不改变本节宿主输入、授权或响应认证规则；Linux TPM实机待验，macOS私有夹具不等于系统保管通过，authority自身／整机回退和已交付根撤销保持边界。

提供方响应固定192B：0..8为`EKDYSKEY`，8为用途，9为状态，10..16零保留，16..32部署ID，32..64当前密文摘要，64..96解锁根，96..128本次挑战，128..192为Ed25519签名。签名消息严格为`b"ekdys-startup-provider-response\0" || response[0..128]`，共160B，覆盖状态和根等全部正文；签名本身不加密响应。用途为Startup=1、Storage=2、StateRecovery=3、Maintenance=4、Recovery=5，入口严格指定。状态Ready=1、Locked=2、Missing=3、Unavailable=4；Ready的解锁根必须非零，在挑战、签名、用途、部署及pin验证成功后才检查，全零根明确`startup_provider_key_invalid`；拒绝状态的摘要及根必须全零，但仍须当前挑战与合法签名。

验证顺序为严格头部／枚举→恒时挑战匹配→固定提供方公钥签名→原用途／部署／pin与规范状态→Ready非零根。格式错误为`invalid_startup_provider_response`，挑战和签名错误分别为`startup_provider_challenge`、`startup_provider_signature`；正确签名也不能绕过`startup_provider_purpose`／`startup_provider_deployment`／`startup_provider_mismatch`。完整响应解析路径只将验签后的规范状态帧解释为提供方拒绝，分别返回`startup_provider_locked`／`startup_provider_missing`／`startup_provider_unavailable`；输入I/O也可返回`startup_provider_unavailable`，该静态错误码本身不证明收到认证拒绝。原帧与定长签名消息、临时根均由Zeroizing owner擦除，无秘密Vec扩容或裸钥getter。非pipe、短长帧及输入I/O仍为`startup_provider_requires_pipe`、`invalid_startup_provider_response`、`startup_provider_unavailable`；旧96B及裸32B响应删除，无兼容猜测。

CLI摘要是部署方独立预期；Ready响应的当前摘要必须与其一致，拒绝响应摘要则严格为零，所选加密记录仍须在签发前核对非零期待。不从本机密文学习或更新期待。普通启动、状态恢复、维护与独立恢复各须对应用途，在线存储只接受原启动选择。正常／拒绝响应跨请求重放均因挑战不同拒绝；签名只证明固定公钥对应的签名方为这次请求签发内容，不证明其选择全局最新。保管方还须核对其自身部署／用途／当前选择政策，不把公开挑战当访问许可。

具体适配仍由受信调用方建立秘密匿名管道，独立公钥与随机挑战不替代传输保密、调用者ACL、系统主密钥保管、恢复主体政策或独立当前权威。FIFO类型不能区分匿名／命名来源；进程不得把192B帧或根写入argv／环境／文件／日志。Locked只阻止后续供钥，不能撤回已导出的根、已开的SQLCipher连接或Host许可；原Host整体锁／Store.lock、管理员proof、freshyes与开始／最终授权各自负责。无远程提供方服务、轮询或同机自证current，不能据此关闭M2-1整组验收。

启动快照文件由共享private_file的StartupCredentials角色唯一读写：euid／私有mode／单硬链接regular file、FD相对访问、608B严格读写预算及非阻塞启动快照目录lease。读取一次，先核对外部完整文件摘要，再以独立用途域`b"Ekdys encrypted startup credentials\0\x01"`和`SHA256(DEPLOYMENT_ID原16B)`绑定完整AEAD认证；不尝试其他期待、旧快照或钥。密码构造复用原随机32B salt／HKDF-SHA256／ChaCha20-Poly1305，每次seal独立子钥；256B规范明文、304B封套、608位小写hex。明文依次为version1、32B引导公钥、32B配置摘要、16B非零签名状态ID、32B状态摘要、32B授权数据钥、1B存储选择tag、32B存储引用摘要、32B存储根和46B零padding。tag为0时存储摘要及根必须全零，为1时两者必须非零，其他tag拒绝；不根据长度或旧格式尝试兼容。完整认证后才检查格式并消费为原BootstrapTrust、状态期待和AuthorizationKey及可选StorageUnlock；明文及钥暂存均Zeroizing，无Clone／Debug／通用解密输出。wrapping key只在单次凭据加载／解锁分支存在，使用后释放，不转入控制owner或插件的长期状态。

解出内容不是启动成功或grant：仍须原ready检查点／签名／当前配置摘要，签名`authorizationState`必须与启动快照内状态ID一致，否则`startup_credentials_state_mismatch`；继而验证sealed政策、当前状态hash／AEAD／绑定并取得原状态寿命lease，才准备TLS、管理员挑战、包和Engine。持久启动仍无旧grant，freshyes和Host开始／最终授权保持。公开易失配置不能借此来源省略持久模式。文件缺失／错误不会初始化、采用空状态或改写配置／检查点／状态。

显式离线封装命令为`--seal-startup-credentials OUTPUT DEPLOYMENT_ID ROOT CONFIG_HASH STATE_ID STATE_HASH [--storage REFERENCE_HASH]`：公开字段严格解析后，从原始pipe先读取32B wrapping key，再读取32B授权数据钥；无存储选择时随后必须EOF，有选择时再读取32B存储根及EOF，精确64B或96B，不提供自动帧长猜测。存储引用摘要必须是非零32B的64位小写hex；钥不进入argv／env／普通配置或日志。命令不读取运行配置或状态，可以先持久保管候选的prospective期待；输出父目录由受信保管方负责，正式启动另强制实际目录分离。首次只create-only同步安装；已有包必须在相同wrapping key／部署绑定下完整认证，并与待保存的全部256B明文恒时比较。相同只同步，保持原inode／mtime及hash；不同明确`startup_credentials_exists`，不覆盖、另选名称或自动更新。安装未知／清理故障按独立`startup_credentials_*`码报告；成功必须完整刷新`startup_credentials_sealed HASH`一行并退出0，输出失败为`startup_credentials_unknown`。丢回执后显式同参数确认，不自动重试。

文件摘要不匹配为`startup_credentials_mismatch`，AEAD／部署绑定／错钥为`startup_credentials_integrity`，认证后的版本／状态ID／padding非规范为`invalid_startup_credentials`；路径、权限、busy及不可用分别使用`startup_credentials_invalid_target`／`startup_credentials_permissions`／`startup_credentials_busy`／`startup_credentials_unavailable`。原配置／检查点／状态错误保留原分类，启动快照加载失败不改这些文件。它们也不由启动快照目录lease原子提交。

外部解锁根和恢复根必须非零，全零输入明确返回`startup_credentials_key_invalid`，不以已知常量保护快照。解锁钥、被保管的授权数据钥及存在时的存储根必须两两不同，避免自封装和角色复用。封装在目标目录或文件I/O之前恒时判同；加载在完整AEAD及规范解析之后、采用数据钥之前恒时判同，两入口均明确返回`startup_credentials_key_reuse`，不改文件。引用语法在完整模式／参数数量检查之后验证；缺参数同时摘要或部署ID错误仍先usage拒绝，不提示供钥。

显式更换普通Startup解锁钥使用`--rewrap-startup-credentials --startup-provider PROVIDER_KEY SOURCE SOURCE_HASH DEPLOYMENT_ID DESTINATION`，只接收受信pipe中的Maintenance提供方响应192B＋新解锁钥32B＋EOF，不提示或输出密钥。完整参数数量与引用语法先校验；新旧解锁钥相同在文件I/O前返回`startup_credentials_key_unchanged`。源／目标实际父目录必须不同，拒绝同目录及其alias；固定取得source→destination两个非阻塞lease并持有至保存／确认结束。源先核对外部整文件hash，再完整AEAD和规范解析，并拒绝源自身解锁钥等于数据钥；新解锁钥等于授权数据钥或存储根也返回`startup_credentials_key_reuse`，重封装完整保留存储选择。随后复用原保留逻辑：新目标只create-only，已有目标用新钥完整认证并恒时比较全部256B明文，相同只sync，不同拒绝。源文件不改写或删除。

成功必须完整刷新`startup_credentials_rewrapped HASH`一行并退出0，输出失败为`startup_credentials_unknown`，显式同参数确认已保存目标时保持其原字节／inode／mtime及hash。该命令不读取配置／检查点／当前状态，不探测或切换运行实例，不修改外部最新期待；新快照仍须原启动流程验证。调用主体是持有旧解锁钥的受信保管方，不把该入口称作在线管理员认证或恢复授权。重封装只更换保护同一数据钥的解锁钥：旧钥＋旧快照仍可取回原数据钥，不能据此声明数据钥轮换、旧快照失效、泄露撤销或外部提供方保管完成；最新快照整文件摘要与新钥须由外部显式交接。

显式更新配置／状态期待使用`--update-startup-expectations --startup-provider PROVIDER_KEY SOURCE SOURCE_HASH DEPLOYMENT_ID DESTINATION CONFIG_HASH STATE_HASH`。完整调用格式、源摘要／部署标识及两项新摘要在供钥前严格解析；从受信pipe只读取Maintenance提供方响应192B＋EOF，不重新提供授权数据钥或存储根。源／目标实际目录分离，固定取得source→destination双非阻塞lease；先核对源整包hash，再完整正常启动用途AEAD／规范解析及密钥角色检查。只在原Zeroizing规范明文中替换配置／状态两段摘要，其余公钥、签名状态ID、授权数据钥、可选存储选择／根及padding保持。恢复用途文件不能直接更新，须先显式recover生成正常启动快照。

新目标沿唯一retain逻辑，以同一解锁钥和新的随机salt只create-only保存；已有目标必须完整认证并恒时比较全部payload，相同只sync，第三内容明确`startup_credentials_exists`且不覆盖。源不修改或删除。成功完整刷新`startup_credentials_updated HASH`并退出0；安装或输出未知仍为`startup_credentials_unknown`，丢回执后显式同参数确认，保留已存在目标的字节／inode／mtime／hash。允许只改其中一个摘要或两者保持原值；相同目标确认不再次seal。

新期待由持有解锁钥及独立摘要的受信保管方明确选择，入口不读取配置／状态来学习期待，也不证明其最新、单调或已提交。可提前保管prospective期待，原current未提交时正常启动仍须拒绝；入口不提交其他owner、不更换外部current、不取得在线管理员身份或grant。新服务继续原检查点／签名／当前状态认证、管理员proof与freshyes。旧快照及独立恢复快照不会跟随更新；需要保管更新后的恢复快照时，另显式prepare_recovery。该能力不提供全局防回滚或旧副本退役。

显式切换已有存储选择使用`--update-startup-storage --startup-provider PROVIDER_KEY SOURCE SOURCE_HASH DEPLOYMENT_ID DESTINATION SOURCE_REF TARGET_REF TARGET_HASH PLUGIN`，仅sqlcipher／Unix实现可用；未启用返回`storage_feature_required`。精确调用格式、源摘要／部署标识、目标非零摘要及合法插件ID先于供钥解析；匿名pipe精确为Maintenance提供方响应192B＋新目标存储根32B＋EOF，不带LF，不重新提供授权数据钥或旧存储根。只接受已有存储选择的正常Startup源，不兼做首次添加／清除或配置／状态期待更新。

固定source→destination凭据双非阻塞lease后完整认证源；源引用pin只能从该快照取得，目标引用由外部TARGET_HASH选定。两引用经原私有有界文件及完整hash解析，完整Context（storeID／plugin／namespace／limits）必须相同；两引用、两数据库及两凭据的六个实际目录须两两分离。分别以内部旧根和显式新根重新核对引用并认证DEK封套，临时DataKey立即销毁；目标根拒零及与解锁钥／内部授权数据钥复用。此入口不打开数据库或取得Store目录lease，认证引用不能证明数据副本完整、已完成handoff或全局最新；完整副本对账／本进程源终态仍由原copy／handoff owner负责。

只替换原Zeroizing明文的存储引用pin／根，其他信任字段与密钥保持；同一解锁钥、用途及deployment沿原唯一retain生成独立不可变目标。已有相同payload只同步确认并保持字节／inode／mtime／hash，第三内容拒绝覆盖。完整刷新`startup_storage_updated HASH`且退出0才确认；安装／输出未知为原`startup_credentials_unknown`，须显式同参数确认，不自动重试／回滚。源及两引用不改，新快照不发布外部current、不撤旧副本／旧钥或授予Host。配置／状态期待若已变化，须另外显式更新；新服务仍验证实际当前状态、原签名／检查点、管理员proof及freshyes。独立恢复快照不会自动跟随存储选择变更。

固定启动入口的存储选择发布使用`--publish-startup-storage --startup-provider PROVIDER_KEY CURRENT OLD_HASH CANDIDATE NEW_HASH DEPLOYMENT_ID STATE CONFIG CHECKPOINT`，Unix可用且不要求sqlcipher。受信保管方先独立保管候选和NEW_HASH，按原copy／handoff核对副本并结束源服务，再提供同一部署的真实状态路径映射。精确参数／摘要／部署及快照／状态相关目录分离在供钥前检查；CONFIG与CHECKPOINT之间的实际目录分离仍由供钥后的原load_configuration入口核验。匿名pipe只接受Maintenance提供方响应192B＋EOF，current pin绑定NEW_HASH候选。CURRENT必须已经存在，CANDIDATE仍是独立目录中的不可变快照；发布是显式替换安装入口的单独职责，其他seal／update／rewrap／recovery入口继续只新建或确认同内容，不覆盖源。

StartupStoragePublication先完整认证正常用途候选，沿其trust验证原ready检查点、签名配置和stateID，并以opaque授权钥认证政策及同摘要／binding的实际AuthorizationStateStore，持有原状态寿命lease。使用同一受信状态目录的运行服务使操作明确busy，不由发布者停止或重试服务。随后固定取得CURRENT→CANDIDATE非阻塞lease，重新核对候选整文件hash和AEAD，CURRENT仅接受外部OLD_HASH或NEW_HASH。两份规范payload均必须有存储选择；签名公钥、stateID及授权数据钥三项分别恒时比较并合并结果，全部保持，否则`startup_credentials_transition_invalid`。两项配置／状态期待允许随独立NEW_HASH更新：候选必须匹配已经提交的实际配置／状态，CURRENT旧期待可过期，不以旧快照冒充现态资格。版本／padding继续由规范解析校验，恢复用途或无存储选择文件明确拒绝。

先同步精确候选File及目录，再沿原状态owner复核当前状态；CURRENT为OLD时复用唯一private_file.replace安装候选精确608hex密文，不重新seal；为NEW时只认证并同步原File，保持字节／inode／mtime，第三状态为`startup_credentials_mismatch`。缺失CURRENT不初始化，候选不删除。配置／检查点仅承担本次认证，状态lease不锁住它们或构成跨owner原子事务；新服务仍须重新核对所有当前文件。lease持有至publish返回，CLI完整刷新`startup_storage_published NEW_HASH`且退出0才确认；替换／同步／输出未知沿`startup_credentials_unknown`及原复合清理错误，须显式同参数确认，不自动重试、回旧选择或重新生成候选。

这只是受信外部选择的本机可靠安装，不是外部最新摘要提供方、全局单活或旧副本退役。状态目录映射必须由受信部署方提供；克隆相同签名绑定与密文到另一目录无法仅凭本地lease检测，同UID绕锁／祖先目录／ACL信任前提保持。发布者不打开数据库、不认证引用封套或证明copy／handoff已完成，也不取得管理员proof或grant；完整数据交接仍由原Store及控制方先完成。允许候选配置期待变化不等于本入口授权政策更新：旧→新配置变更由独立的签名策略发布职责负责，普通入口仅收紧，停机扩权按包发布契约执行；历史管理员／主体及整个授权binding是否连续不能由旧启动快照单独重证，不宣称全部权威字段恒定。StorageUnlock继续固定本次启动的路径与整文件pin，发布不会热更新旧实例；新服务必须以外部NEW_HASH重新管理员证明、批准并打开目标。独立恢复快照不会自动跟随，外部保管、恢复主体政策及完整备份继续验收。

受保护存储源使用`--serve --startup-provider PROVIDER_KEY --storage-credentials REFERENCE [--storage-copy TARGET_REF TARGET_HASH] --startup-credentials CREDENTIALS CREDENTIALS_HASH DEPLOYMENT_ID STATE CERT KEY CONFIG CHECKPOINT WORKER APP [EXTENSION]`，仅显式sqlcipher／Unix实现可用。源引用hash只从已认证启动快照读取，命令行不再附第二个源hash；原`--storage REF HASH`为独立手工供根方式，含存储选择的快照不能混用或忽略该选择。缺受保护来源／缺内嵌存储选择返回`startup_credentials_storage_required`，未选受保护存储却快照内含选择返回`unexpected_startup_credentials_storage`。当前`--check-config`明确拒绝含存储选择的快照，含选择的包必须沿该serve入口验证完整装配，不能以无存储检查宣称存储可用。

源引用及目标引用仍核对实际目录分离、精确Context和原准入包，源hash不匹配仍为`storage_reference_mismatch`。控制owner只持原凭据绝对路径、整文件hash、部署绑定及引用摘要的StorageUnlock；不持明文存储根、解锁钥或数据钥，也不复制另一套current。`create storage`／`open storage`／`unlock storage`先刷新`storage_provider_required`与新的公开挑战，经原有界ControlInput读取精确192B、Storage用途响应并核对原启动摘要与部署，再重新取得原凭据短lease、核对原整文件hash／AEAD／规范和原引用，临时根只用于该引用封套的认证，DataKey才移交原actor。供裸存储根不会回退成功；读取原快照失败或换成另一份同钥同引用的有效快照仍拒绝，不能热切换运行中的trust／state／存储选择。提供方短读、非pipe及输入不可用统一使用上述provider分类；owner退出及输出未知保持原存储监督收尾。目标copy／handoff继续显式供其目标根，不从源凭据推断目标钥。

解锁或DataKey生成不授予Host权限，整体锁／冷解锁／freshyes／start保持各自原条件。保存新快照只建立同一认证交接快照，不自动发布外部最新期待、改变当前实例、撤销旧快照／旧根或证明数据库快照新鲜度。M2-1的系统保管提供方、外部最新权威与失钥恢复授权仍分别验收。

更新以新不可变快照及外部新期待显式交接，不新增controller journal或Ready／Pending事务。新快照可以先于原配置／状态提交保管，但其引用的当前文件尚未提交时正常启动必须拒绝；分别沿原owner的恢复入口确认后，才能使用新的单一期待。准备候选密文和新启动快照整文件摘要均须由外部控制方持久保管，启动快照本身不包含该状态候选，也不代替其ACK。旧快照和新hash混用、旧快照引用旧状态而当前已变均拒绝。若整套文件与凭据、数据和外部期待一起回退，本地仍不能证明全局最新；wrapping key和最新启动快照整文件摘要的独立保管、平台解锁／轮换与恢复授权继续是M2-1产品门槛。取舍见[ADR-0022](../../decisions/0022-protected-startup-credentials.md)，实际状态见[记录](../../development/m2/startup-credentials.md)。

独立恢复使用两个显式离线入口：`--prepare-startup-recovery --startup-provider PROVIDER_KEY SOURCE SOURCE_HASH DEPLOYMENT_ID DESTINATION`和`--recover-startup-credentials --startup-provider PROVIDER_KEY RECOVERY RECOVERY_HASH DEPLOYMENT_ID DESTINATION`。前者从pipe读取Maintenance提供方响应192B＋独立恢复钥32B＋EOF，完整认证正常启动快照后保存恢复快照；后者只读取Recovery提供方响应192B＋新解锁钥32B＋EOF，完整认证恢复快照后保存正常启动凭据。两者精确224B，完整参数数量与公开引用语法先于供钥检查；第一帧沿上述provider分类，第二份新钥沿原authorization_key分类。恢复不需要原解锁钥或原启动文件，不输出任何明文秘密。

只更换恢复根使用`--rewrap-startup-recovery --startup-provider PROVIDER_KEY SOURCE SOURCE_HASH DEPLOYMENT_ID DESTINATION`。受信pipe精确接收Recovery用途5签名响应192B＋新恢复根32B＋EOF，签名响应绑定所选源Recovery的独立摘要、部署及本次挑战。`startup_credentials::rewrap_recovery`直接执行Recovery→Recovery，不读取正常Startup文件或原正常根，不生成中间Startup快照。源／目标的完整认证、双目录lease、不可覆盖保留和unknown确认共用原transfer／read／open／retain；保留完整256B payload，仅改变外层恢复根。新根须非零，且不得复用已知源根、授权数据钥或存在的存储根。

恢复快照使用精确独立用途域`b"Ekdys encrypted startup recovery\0\x01"`，沿同一256B规范payload／304B封套／608hex和deployment绑定，保留全部公钥、配置／状态期待、授权数据钥及可选存储选择。正常load／rewrap／StorageUnlock固定正常启动用途，不能直接消费恢复文件；恢复入口固定恢复用途，不能把普通启动文件猜作恢复文件。四个离线转换共用唯一read／open／retain、规范字段与角色判同，不另造文件writer或通用密钥导出。

恢复授权在此受限适配中定义为**外部独立恢复钥和独立最新恢复文件摘要的持有权**，不是在线管理员证明或提供方账号授权。独立恢复钥具有解出完整快照秘密的权限，须由受信恢复保管方使用系统安全随机源生成32B高熵秘密并独立管理；不是口令或低熵字符串，不能用补齐口令代替。不得与原解锁钥、授权数据钥或存在的存储根复用。恢复的新解锁钥必须与恢复钥、授权数据钥、存储根不同；恢复入口无法证明它与已经丢失的历史解锁钥不同。同用途的正常解锁钥或恢复根重封装在原／目标钥相同时均返回`startup_credentials_key_unchanged`；准备Recovery与恢复为Startup这两种跨用途转换输入两钥相同，则在文件I/O前返回`startup_credentials_key_reuse`，其他数据钥角色在源完整认证后、目标安装前检查。

恢复相关离线入口仍固定source→destination双非阻塞lease和实际目录分离；只新建或在相同目标钥／用途下认证全部相同payload后同步确认，保持原字节／inode／mtime及hash，第三内容拒绝。沿共享StartupCredentials文件角色和608B预算，路径／权限／busy／摘要／完整性／规范／安装错误保留原`startup_credentials_*`分类；用途错误为`startup_credentials_integrity`。准备、实际恢复和恢复根重封装成功分别完整刷新`startup_recovery_prepared HASH`、`startup_credentials_recovered HASH`或`startup_recovery_rewrapped HASH`并退出0，安装或输出未知仍为`startup_credentials_unknown`；显式同参数确认，不自动重试、删除或更新源。

正常Startup及主Recovery均不可用时，只允许使用**预先独立保管且仍可认证的备用Recovery、对应恢复根及独立摘要**，沿同一恢复／重封装入口处理；备用副本只保存当时认证的payload，不保证其期待匹配当前配置／状态。没有合法可解锁Recovery时明确拒绝，不从密文推导根、采纳文件自身摘要、自动重置数据钥或建立空库。备用渠道不自动获得系统恢复主体资格、全局最新权威或旧根撤销能力。

恢复为Startup仅重建一份由新解锁钥保护的启动快照，不恢复数据库文件、授权状态候选或配置事务，也不更改当前实例或发布外部最新期待。新的恢复文件摘要和恢复钥仍须独立保管；当前配置／状态／存储选择变化后须明确准备对应快照。新服务必须重新通过原ready检查点、签名、当前配置／状态hash、管理员proof和freshyes；旧恢复快照不能跳过这些核对或恢复旧grant。整套文件与外部期待一起回退、本机同用户绕锁、备用Recovery组合的产品保管、已泄露根处置、全局旧钥／副本退役和完整备份政策仍另验。

显式[恢复副本接收验证](../../development/m2/startup-credentials.md#恢复副本的接收验证)API／CLI已实现；本机验证范围及剩余资格见[进度](../../development/progress.md)。入口沿新Recovery挑战认证并同步同一副本，不生成正常Startup或导出钥；精确API、CLI、输入／回执及unknown确认只在该章节维护。接收确认与后续recover、真实独立备份及恢复人批准分别承担职责，不据此取得全局最新或完整产品保管资格。

启动顺序为参数/端口→外部可信公钥与当前预期摘要→检查点就绪及root/hash核对→有界签名配置及验签→原payload摘要核对→管理员/业务主体及持久状态标识绑定→按需供钥及政策/持久状态完整认证解密、取得状态lease→TLS配置准备→单次管理员启动认证→包准入/部署能力绑定→Engine初始化→监听及后台owner。易失授权在包准入后逐项请求启动同意，允许时才批准及执行worker初始化；持久模式无论当前整体锁位，都只安装包进入管理态，不请求启动同意、不创建grant或执行initializer，后续批准须走下文加密决定提交。易失模式逐项确认已观察到空EOF时正常结束启动，不将其视作拒绝扩展后继续执行；完整拒绝与输入故障的区别见[事件契约](events.md)。`net::Config::load`在请求同意或执行worker前一次读取证书/私钥并构造仅TLS1.3的ServerConfig；保留原静态错误分类，凭据错误先于TLS，TLS文件/解析/配对错误先于包同意及worker错误。原始私钥缓冲在解析成功或失败后均执行原有清理；就绪Config私有持有解析后TLS配置、端口与凭据，不保留路径或原始文件缓冲。`Net::bind`消费同一Config，只建立listener及运行状态，不重新读取或解析启动文件；删除旧公开路径字段和bind内读取路径，不保留双轨入口。准备成功后的文件修改/删除不改变该次配置，新启动重新读取；受信操作者仍须保护准备前/期间的启动文件。加载成功不表示客户端信任、证书期限/主机名验收、端口可绑定或服务就绪；未准备成功不请求能力同意、不启动worker或listener，也不缓存失败供后续启动复用。

TLS握手及HTTP读取没有WS出站通知时，Unix适配只poll原TCP fd，每轮至多原25ms检查shutdown/close及原绝对期限；内部空轮询继续等待，不把25ms当提前TLS失败，也不刷新三秒握手期限。已有WS双fd通知/队列及部分帧归属保持，空缓冲Read立即0。实际停机仍依赖系统调度，不承诺硬实时。真实TCP红绿与原生命周期验证见[加密策略同批记录](../../development/m2/sealed-authorization.md)。

`WORKER_EXECUTABLE`由受信app入口在组装时固定相对调用进程当前目录的含义，再通过Evaluation注入Engine，规则及受信边界见 [事件契约](events.md)；worker执行工作目录仍为`/`，不从PATH隐式选择程序。该Unix根目录是隔离执行的工作目录策略，与部署资源的安装位置分别定义。

启动文件适配仅实现Unix；非Unix可执行入口仍返回`control_unsupported`。TLS证书/私钥由`config_file`读取，保留原文件类型、65,536字节预算及私钥私有mode检查，TLS包装保留原invalid/permissions/unavailable分类。凭据和检查点由发布模块的同一目录fd/目标File适配读取，并复用下文两目录锁、有效UID、私有mode、单硬链接及最终symlink拒绝规则。签名配置上限8,192字节、解码payload上限4,096字节、检查点上限512字节，均有限读取并复核实际目标；凭据加载仍区分`file_unavailable`、`secret_file_permissions`、`invalid_file`。不重复打开目标或先从未受信文件学习期待。配置/检查点锁和File只保留至该次验证完成，不随服务存活；持久授权状态另有下文独占生命周期lease。受信操作者仍须保护祖先目录和ACL，不提供磁盘/NAS I/O硬期限或全部同用户绕锁竞态防护。读取注入签名策略及TLS证书与私钥；机密授权快照还须按下节独立供钥。不据此声明通用业务持久化或平台沙箱。

2026-11-06，M2 显式主体绑定通过两主体范围的契约评审。凭据、网络、Engine 和 actor 的调用关系与完整回归结果见[M2 主体记录](../../development/m2/subjects.md)。正式身份和持久授权另行验收。验签后的内部payload统一为`{"administrator":{"id":"administrator:owner","publicKey":"<独立管理公钥64位小写hex>"},"subjects":[{"id":"subject:alpha","credentialHash":"<64位小写hex校验值>"},{"id":"subject:beta","credentialHash":"<另一个校验值>"}],"authorization":[{"id":"dev.example.application","packageHash":"<精确包摘要64位小写hex>","capabilities":["host.app.handle"]}],"authorizationState":null}`，参考容量仍精确两个主体。ID总长最多64字节，`subject:`后必须非空，后缀首字符为ASCII小写字母或数字，其余仅同类字符、点或连字符。ID是非秘密机器标识，避免放入姓名、邮箱等私密内容；命名空间不能与插件ID混用。`credentialHash`字段必填：严格64位小写hex字符串表示可用校验值，显式JSON `null`表示该主体的引导凭据已被当前签名策略撤销；缺失不等于撤销，也不生成默认凭据。两个主体都可撤销，管理员仍独立认证。重复ID、两个可用校验值相同、任意层重复/未知字段、类型/数量/格式错误和旧`credentialHashes`对象均明确拒绝，没有位置身份默认值或兼容解析。

签名payload还必填`authorizationState`：显式JSON `null`选择进程内易失授权；严格32位小写hex且非全零的16字节状态ID选择整体锁与逐能力决定的加密持久状态。缺失、未知类型、空值、大写/长度错误和全零ID明确拒绝，不保留缺字段的旧格式兼容。该ID是独立非秘密机器标识，不保存锁状态、当前摘要或任何许可；状态文件路径和当前摘要由外部控制方另行提供。离线限制发布、恢复及两类在线apply均禁止更改该签名选择或状态ID，返回`authorization_state_changed`；有意更换权威须新的受信初始化和新进程。

两份引导令牌仍由受信提供方分别用系统安全随机源生成32字节，编码为64位小写hex，只在获准登录的内存流程中交付，不放原始令牌文件、argv、URL、页面源码、日志或报告。校验值保持`SHA-256(UTF-8("Ekdys bootstrap credential") || 0x00 || ASCII(原始64位小写hex令牌))`，不对hex解码后的令牌求摘要；摘要与ID独立，允许受信owner更换凭据而维持ID。格式不能证明熵，不适用于人类密码或低熵字符串。摘要不可直接登录，不提供hash登录模式。

`BootstrapConfiguration`唯一验源并验证管理员/业务绑定，业务绑定中的显式null转为既有不可用校验值状态，业务绑定移交`BootstrapCredentials`后由Config消费并转移给唯一Sessions，Engine只接收该次解析派生的不可变ID元数据并独占每主体请求号，不持凭据或第二份认证/撤销状态。会话匹配后的数字槽仅用于内部资源索引；客户端输入事件的source、client执行样本的subject和会话/凭据管理目标均使用配置内完整ID，不根据槽号拼接身份，不接受客户端指定source。配置顺序改变不改变同一凭据代表的ID；重启仍创建新会话和新请求号，不取得跨重启去重资格。文件仍采用原私有类型/权限检查及新的有界签名封套；摘要是单向校验，签名是来源认证，两者均不加密元数据。仅替换文件而不能取得外部根对应签名时，不得重新绑定允许登录者；操作者、二进制和公钥注入仍属于信任前提。正式账号产品模型尚未交付；供钥记录、系统接收者校验与独立恢复接口已有本机实现及证据，独立秘密根保管、独立当前权威及目标系统恢复资格仍待真实部署验收，具体分界见[M2收尾核对](../../development/m2/closeout.md)。受限持久授权及单一配置管理员启动认证见下文。

### 替代恢复快照与本地旧文件退役

正常解锁仍可用而旧恢复根丢失时，先沿原`--prepare-startup-recovery`生成新Recovery，并独立可靠保管新恢复根及返回摘要；原流程不覆盖或删除任何来源。第二阶段显式调用`--retire-startup-snapshot --startup-provider PROVIDER_KEY SOURCE HASH ID REPLACEMENT NEW_HASH OBSOLETE OLD_HASH STATE CONFIG CHECKPOINT`，专用帮助为`--help-startup-retirement`。SOURCE是正常Startup快照，REPLACEMENT是已经存在的新Recovery，OBSOLETE是受信调用方凭预先独立OLD_HASH选定的本地旧项。旧根遗失后无法认证旧项的AEAD用途或payload，故入口称snapshot退役，不假定旧项的Recovery身份或历史关系；不能现场读取旧文件来学习删除期待。

三个摘要及部署严格解析，OLD_HASH必须与HASH及NEW_HASH分别不同。供钥前检查三个实际私有父目录两两分离，并各自与state／configuration／checkpoint目录分离；状态与配置／检查点的原位置规则保持。匿名pipe只接受Maintenance用途、绑定SOURCE独立HASH的192B提供方响应，随后恰32B新恢复根及EOF；无旧根输入、裸wrap兼容或供钥失败回退，不从新文件推导NEW_HASH。新恢复根在文件I/O前拒绝复用正常wrap，完整认证后仍按原规范拒绝复用授权数据钥或存储根。旧根已遗失时无法证明新根与它不同，新高熵根的生成及可靠保管仍属受信保管方。

`StartupSnapshotRetirement`先认证SOURCE的hash／正常用途／部署，再验证原ready检查点、签名配置、签名stateID、sealed政策及精确current，持原state寿命lease。只AEAD有效而配置／状态期待陈旧的SOURCE明确拒绝；使用同一实际state目录的运行服务使操作busy，不主动停服。随后固定按source→replacement→obsolete取得三个非阻塞目录lease，重新认证SOURCE及REPLACEMENT独立摘要、Recovery用途、部署与规范payload，对完整256B恒时比较，任何字段不同为`startup_credentials_transition_invalid`。有存储选择时只比较其认证字段，不打开数据库或证明其备份可用性。

先同步同一已认证REPLACEMENT File及目录，再复验current；旧项存在时，只接受精确OLD_HASH及608个字符的规范小写hex，复用private_file核对已读FD与原名称dev／ino、euid、private、regular、单硬链接后unlink并同步旧目录。旧项缺失分支仍必须完整认证当前SOURCE和REPLACEMENT、核对全部payload并同步新副本及旧目录，才确认最终条件；第三内容拒绝且不删。private_file删除仅开放给原AuthorizationArchive及StartupCredentials两个角色，按各自角色保留permissions／unknown错误，配置／检查点／当前授权状态／存储引用没有通用删除资格。

成功须完整刷新`startup_snapshot_retired OLD_HASH NEW_HASH`并退出0，只确认选定新副本已认证同步、指定本地旧名已缺失。原hash／AEAD／私有权限／busy错误保持；unlink尝试后、同步失败或成功回执写出失败明确`startup_credentials_unknown`，由操作方显式同参数重新认证确认。不自动重试、重建旧项、创建或覆盖替代项，也不更新外部current或恢复Host grant。三个快照lease和原state lease由本次调用持有至返回；配置与检查点仍沿原短期加载owner，不声称跨owner原子快照或跨进程回执原子性。

该流程只关闭“正常源仍当前、旧恢复根丢失后的替代与精确本地旧项退役”。旧根与任何旧密文已泄露时，其中相同授权钥／存储根仍可被恢复；本地unlink、外层重封装或提供方拒旧pin均不撤回已导出秘密，不等于内层密钥轮换、全局副本退役或物理安全擦除。正常wrap及全部可用恢复根同时丢失仍明确不可恢复，不生成替代数据钥或空状态。系统主密钥／调用者seed保管、OS调用者／最终接收者身份与系统访问政策、独立当前权威、恢复根泄露后的内层密钥迁移、全局旧副本退役，以及DB可恢复性和各平台资格继续分别验收。

### 签名部署能力上限

签名payload的必填`authorization`可表示公开部署元数据数组，或下节定义的机密策略密文对象。公开数组精确为最多两个`{id,packageHash,capabilities}`条目的数组，不包含用户批准、撤销历史、审计、个人信息或秘密。`id`遵循manifest插件ID规则，`packageHash`为严格64位小写hex，能力列表最多8项，空列表和空政策合法。重复ID/摘要/能力、未知字段/能力、错误类型及缺失字段明确拒绝，没有缺省全允许或旧payload兼容。两种形式由同一签名和独立当前摘要选定，不从解密失败回退到公开形式。用户同意及审计账本仍必须加密持久化，不适用公开元数据例外。

`packageHash`复用[包准入](package-admission.md)对原manifest与实际JS字节的SHA-256算法，覆盖身份、publisher、全部权限scope/purpose/required、entry及源码。Package保留准入时已计算的32字节摘要，只读借用，不重读文件或重序列化manifest。某包缺少对应ID时上限为空；存在同ID但摘要不同为`authorization_package_mismatch`，精确包中未声明的能力为`authorization_capability_undeclared`。不带`--packages`的原配置预检只检查政策schema，不读取包，不能证明具体包匹配；显式组合预检和停机发布按包准入契约读取实际候选。正式启动在包准入后、任何包同意前核验完整组合。

政策允许仅表示可请求。初始入口只对政策允许的能力显示原逐项同意并读取yes；被禁止项明确输出`policy_denied <plugin-id> <capability> <scope>`，不读取该项确认。缺少必需能力的包保留安装且禁用，不执行初始化worker；TLS及认证后的受信管理可正常启动。允许项仍须本次明确yes才沿Host决定和启用，不能从签名、历史同意或安装直接恢复许可。完整用户同意未建立前读到EOF仍停止启动。

同一`--publish-credentials`与检查点事务同时约束凭据及部署政策。候选只能删包条目或删除既有精确包的允许能力；新增包、改包摘要或增加能力返回`authorization_update_not_restrictive`，全部预检失败不安装pending。扩权或更换产物须独立签发，通过[停机包发布](package-admission.md#持久部署的停机插件包发布)显式提交，并由新进程重新认证／逐项同意；普通发布、在线应用和收紧恢复仍不得扩权。已有持久状态的部署可保留原状态身份和历史；该入口不恢复已撤销登录凭据。原主体凭据的单向收紧同批成立。

已认证管理者可提交`apply authorization <独立新payload摘要>`。入口沿原路径/检查点/root读取并验证完整签名快照、原管理员及两个稳定主体ID，再把唯一政策owner移交原actor控制队列。文件I/O/验签在actor外，Engine只核验已准入原Package并调用同一Host批量收紧；成功不自动授予能力，不恢复运行期已撤销的grant。两包先全量预检，再一次分配代次更新，错误不得半应用。政策不变幂等，不花费代次。Host的决定、启用、开始及最终验票均受该上限约束。

禁用应用时Engine清除state/view，取消扩展和排队；只限制扩展时保留应用。原inflight仍由同一owner监督和join，旧结果在最终授权处拒绝；已交付内容和已完成提交不回滚。原actor在处理命令时生效，不能抢占此前同步执行。运行期approve仍需要原新yes，Host随后拒绝政策禁止项；start同样不能越过政策。`control_ok`确认当前Engine已收紧并发出取消信号，不等于join、客户端已接收或磁盘最新权威。

`apply credentials`仍仅更新Sessions，`apply authorization`仅更新Engine/Host；两者不是跨owner原子事务，分别报告两项操作的结果。文件发布本身不自动影响已运行实例。邮箱满明确`control_unavailable`；直接管理命令的配置准备、actor转交及回执共用原3秒绝对期限，过期策略不转交，最终交付复核及失败／未知语义由[管理请求寿命](events.md#管理请求寿命与失效准入)统一维护。超时不能证明已开始动作未执行，原停机／回收规则保持。复制／备份／交接沿[存储契约](storage.md#复制与对账的协作取消)把同一期限、本次取消及原shutdown传入同步存储检查；取消不改写已准入提交或清理结果，其他控制动作不因此获得可撤销保证。政策更新不替代业务主体认证、TLS、用户同意、Host最终授权或OS隔离。部署政策跨启动继续禁止已移除能力；整体锁及应用／扩展逐能力决定是否持久由签名`authorizationState`选择，见下节。实现与实际取证见[部署授权记录](../../development/m2/deployment-authorization.md)。

2026-11-06部署上限增量在本机第一方范围受限Reviewed：核心/实际CLI/Python TLS分工实现及跨职责只读复核，343Rust功能＋1doc、56SDK/Web、117Python和90Markdown随原完整计划通过。原OpenSSL向量及新schema独立向量均保留验证；具体源码/产物、失败及获准重跑、资源和未验收范围见[验证记录](../../development/m2/deployment-authorization.md)。不外推完整账号、持久用户同意/审计、性能或其他平台资格。

### 加密管理员授权快照

机密策略将同一必填`authorization`设为精确对象`{"sealed":"<2144位小写hex>"}`，不再同时保存公开能力数组。对象多字段、未知字段、非字符串、大小写/长度/编码错误拒绝。原公开数组只适合无个人信息/秘密的部署元数据；这是两类有效用途，不是缺钥或坏密文时的兼容回退。密文解锁前`allowed_capabilities`明确`authorization_key_required`，因此直接调用Engine也不能绕过。

封套固定1072字节：32字节系统随机salt及1040字节ChaCha20-Poly1305密文/tag；明文固定1024字节，严格二进制格式、非零u64修订、最多两包/每包八cap及零填充，不压缩。外部32字节主钥仅由受信入口的匿名pipe移交唯一`AuthorizationKey`，无Clone/Debug/裸钥输出，不放argv/env/配置/临时文件。每次seal用既有ring HKDF-SHA256及新salt派生独立子钥，子钥只seal一次，nonce固定零只在该子钥内使用；不导入或重置原MemoryKey。salt、格式用途域及上下文完整认证。上下文由用途域、外部签名根、管理员ID/公钥及排序后的两稳定主体ID计算；主体顺序和credentialHash变化不改变上下文，根/管理员/主体替换则必须认证失败。包hash仍绑定manifest范围/用途/required与JS。

显式手工来源的正常启动/预检先完成原ready、签名、独立当前摘要及严格schema验证；若为sealed或选择持久整体锁，stdout刷新`authorization_key_required`后仅从pipe原始fd直接读32字节入Zeroizing数组，不借std stdin缓冲、不预读后续proof。预检还要求EOF，不接受多余字节；正常服务保留后续管理员认证和控制输入。钥缺短/不可用/非pipe分别明确`invalid_authorization_key`、`authorization_key_unavailable`、`authorization_key_requires_pipe`；错钥/被修改密文为`authorization_integrity`。所有拒绝发生在TLS准备、管理员challenge、能力同意、Host/worker和listener前，无空政策初始化。成功后原控制owner独占主钥，用于后续原路径的sealed在线更新及独立持久锁；Net/Engine/actor/插件均不持该钥，只接收解锁后的原typed政策。钥不提供OS保管、自动生成、轮换或失钥恢复；缺失时必须从原外部供钥方恢复，不能重建空账本。

准备入口`--seal-authorization TRUSTED_BOOTSTRAP_KEY REVISION`只接受匿名pipe中的32B钥＋有界、UTF-8的未签名完整公开payload，要求EOF，输出并刷新`sealed_authorization <2144hex>`。明文payload保持内存，不先写配置或临时文件；该命令不签名、不授予、不发布、不产生当前权威。外部签发方把返回密文作为authorization唯一字段，再沿原signer签名，并独立保留原/新期待。原payload预算增至4096以容纳密文，8192封套、512检查点和256控制行保持。

普通`--publish-credentials`允许两份完全相同sealed策略的凭据收紧；密文有变化必须使用`--publish-authorization`，参数与原publish相同，pipe输入为32B钥＋新签名封套及EOF。它在原pending之前验证old/new解密、同一上下文、包/能力只收紧及修订严格增加；同一密文幂等。允许公开→sealed保密化并核对子集；sealed→公开降级拒绝。普通发布无法仅凭新签名推断密文收紧，返回`authorization_key_required`并保持两文件。机密管理员政策不新增第二套文件、锁序、临时项清理或提交点；独立运行整体锁使用下文自己的单文件权威。

所有收紧事务的sealed恢复均使用`--recover-authorization`（同参数、key32＋签名封套），包括pending-new和ready-new的应答丢失确认；必须认证候选密文。普通recover无旧密文可供证明，返回`authorization_key_required`，不以新文件已安装跳过供钥。原pending→配置→ready前推、unknown、不回滚/自动重试和显式对账继续成立；普通reconcile只观察签名/当前检查点，不授予能力或证明解密成功。在线`apply authorization`沿控制owner保留的钥解锁，然后仍交同一actor/Host全预检及最终验票；已以sealed启动的实例拒绝公开降级。仅公开政策且显式易失授权的启动没有供钥owner，须显式重新启动后才能采用sealed，不能自动读其它钥文件。公开政策加持久锁的实例已有同一供钥owner，可以认证后接收只收紧的sealed政策；一旦采用机密政策，后续不降为公开。两类政策仍不能混同持久用户批准。

固定密文长度隐藏策略条目数和内容长度，不隐藏配置更新时序、管理员/业务非秘密ID、当前摘要或全部外部元数据。这是离线签发的加密管理员限制，仍需新的明确同意，不自动恢复Instant/票据；管理员政策快照本身不保存本进程同意、runtime revoke或决定历史，下文持久状态独立保存有界已提交选择。外部root/钥/当前期待保管、整套文件与凭据回退、ACL/同euid绕过、断电/NAS和低配长期等门槛保持。实际评审/故障旅程与范围见[验证记录](../../development/m2/sealed-authorization.md)。

### 加密持久整体授权锁

持久状态保存本次配置管理员对同一Host的整体`lock authorization`／`unlock authorization`及精确包／能力Allow或Deny的已提交决定历史，锁位和最新逐项选择由认证段基线与当前段历史重放得到。它不保存grant、期限、Instant、票据、启用态、可信时间或Host授予结果；这些选择不是两名业务主体各自的授权账本。签名`authorizationState`非空时，serve和check-config都必须提供`--authorization-state STATE_FILE EXPECTED_STATE_HASH`；省略为`authorization_state_required`，显式易失配置却传入状态选项为`unexpected_authorization_state`。`EXPECTED_STATE_HASH`必须是外部控制方独立保管的当前密文ASCII字节SHA-256，以64位小写hex传入，不从待读文件自动学习。路径均显式传入，不限定机器上的部署位置。

状态明文固定1024字节，布局如下；未使用字典槽、基线值槽、历史槽及保留字节必须全零。当前文件只保存本段基线及本段事件，早期完整段以原密文归档；基线不是同段事件的第二份末态表。

| 字节位置 | 内容 |
| --- | --- |
| 0 | 格式判别字节1 |
| 1 | 目标字典数量，u8，最多16 |
| 2–3 | 当前段已提交事件数量，u16大端，最多256 |
| 4–35 | 32字节直接前驱密文摘要 |
| 36–43 | 当前段起始累计修订，u64大端 |
| 44–75 | 上一完整段密文摘要，初始段全零 |
| 76 | 段基线整体锁：0锁定，1解锁 |
| 77 | 段基线目标数量，u8，不超过字典数量 |
| 78–79 | 保留零字节 |
| 80–591 | 16个32字节目标键槽 |
| 592–607 | 按字典前缀排列的16个基线值槽：0 Deny，1 Allow |
| 608–863 | 256个单字节事件槽 |
| 864–1023 | 规范零填充 |

初始段起始修订为1、基线locked且无目标、上一完整段摘要全零；只有真正初始空段的直接前驱为零。轮转后的基线精确继承旧段的有效锁位及全部已见目标的最新选择，起始修订等于旧段累计修订，上一完整段摘要锚定旧密文。起始修订只能为`1 + 256 × 已轮转段数`；累计修订为起始修订加本段事件数，运算溢出明确`authorization_revision_capacity`而不回绕；每次同值决定也递增并保留事件。编码0为整体锁定、1为解锁、`0x10..0x1f`为目标索引0..15的Allow、`0x20..0x2f`为同索引的Deny，其余值拒绝。字典先保留全部基线目标的稳定顺序，再按本段首次引用追加，不能移动、重复或淘汰。完整认证后检查字典、基线、事件引用及全部填充，再由基线重放本段。普通后继必须完整保留段基线、起始修订、上一段摘要及旧事件前缀，恰追加一条typed事件；不能仅因最终状态相同而改写历史。

每封套固定1072字节，由32字节随机salt、1024字节密文及16字节tag组成，文件只含2144位小写hex，无换行或尾随数据；文件owner另设4096字节有限读取边界。缺失、截断、错误编码、错摘要、错钥、坏tag或非规范已认证明文均拒绝，不初始化空状态、不降为易失授权，不保留旧单段格式、短格式或仅最新决定快照的兼容解析。

每项目标标识为独立用途域下的SHA-256，绑定已准入包的完整摘要及能力名；完整包摘要包括manifest声明范围、用途、required标记及JS源码。未声明能力返回`authorization_permission_undeclared`。同一状态最多保存16个精确目标键；达到上限后新标识返回`authorization_decision_capacity`，不淘汰旧目标或撤销。包变化产生新标识，不能继承旧Allow；旧目标继续占用预算。每段最多256条已提交事件，满额返回`authorization_history_capacity`，不覆盖、折叠同值事件或自动轮转。只有下述显式停服轮转可以在保留旧密文、全部已见目标与有效选择后开启新段；16目标预算跨段保持，不借轮转淘汰旧撤销。有本段剩余容量时，已有目标和整体锁仍可追加决定。Deny及整体锁操作在准备候选前已使原Host失效，随后即使因任一容量限制失败，也沿原监督停机／join，不能为等待审计空间而继续使用已撤销许可。Allow和解锁未提交时不创建新grant或补偿解锁。

状态复用同一外部`AuthorizationKey`及ring标准ChaCha20-Poly1305／HKDF-SHA256原语，使用新的独立用途域`Ekdys segmented authorization history\0\x01`，直接拒绝旧单段格式和最新决定快照；每次seal新salt派生一次性子钥，不重置进程内MemoryKey或复用管理员政策子钥。状态上下文还将签名状态ID与原root／管理员ID及公钥／排序稳定主体集合绑定；更新凭据校验值或调整主体顺序不换状态权威，根／管理员／主体／状态ID更换则认证失败。完整认证成功后才解释基线及历史、重放锁位和决定，固定临时明文和原始派生字节由Zeroizing持有，密钥不进入actor、worker、插件或网络客户端。文件及恢复候选均不含明文锁位或用户决定；受信stdout交接仍暴露修订、摘要及操作时序元数据，不作为面向业务客户端的日志或接口。

生产共享私有`private_file::Target`负责同一套fd相对读写／临时项／同步／原子安装，配置发布保留其原事务owner。状态最终父目录须由有效UID拥有且group/other mode为零，最终目录及目标symlink拒绝，目标须私有regular／单硬链接；状态目录与配置、检查点目录的实际dev/ino分别不同，不能靠路径拼写绕过。`AuthorizationStateStore`独占一个状态目录File并在整个服务生命周期保留非阻塞独占lease，不增加线程、轮询或锁文件；第二个协作实例、初始化或离线恢复明确`authorization_state_busy`。提交只使用原目录fd，不另开并重新锁定；原监督器完成后台join后才释放状态owner。该lease用于排除同一状态上的并行活跃Host，不能防同euid绕锁、祖先替换、ACL越权或另一机器访问。

共享写入器先完成私有临时文件的权限设置、完整写入和文件同步，再消费式关闭写入句柄，全部成功后才尝试创建或替换目标名称。写入或同步失败也先尝试一次关闭，再清理本次创建的临时项；关闭错误可见，不依赖析构确认，也不自动重试可能已经释放的描述符。此阶段尚未尝试安装，原目标保持不变，沿原角色返回`*_failed`或临时项清理失败的`*_cleanup_failed`；安装尝试后的未知结果仍由各事务owner按原协议处理。该顺序覆盖共用写入器的配置、检查点、授权状态／归档、启动快照、供钥记录及适用的系统凭据／存储引用，不代替各自事务或目标文件系统验收，也不保证所有平台在关闭被中断后立即回收句柄。

初始化命令为`--initialize-authorization-state CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_CONFIGURATION_HASH STATE_FILE`。先沿原ready／签名／当前配置检查验证必填持久标识及目录分离，再从匿名pipe读恰32字节钥和EOF；机密管理员政策同样认证。只创建locked、修订1、空字典和空历史的状态，不授予能力。成功输出并刷新`authorization_state_initialized <STATE_HASH>`且退出0。初始成功应答丢失时，同命令只允许重新认证并同步已经存在的同一初始状态，返回原摘要且不重写；其他已存在状态返回`authorization_state_exists`，不采纳后继或重置。输出或可能提交后的同步失败保守`authorization_state_unknown`，文件完整性／钥错误仍明确拒绝。

正常启动先核验签名选择、独立状态期待和完整AEAD，再准备TLS及请求管理员证明。持久模式始终进入管理态：加载已准入包、绑定部署上限并安装，但不请求启动同意、不创建批准、不启用或执行initializer／worker。状态locked时还在任何grant／启用前锁Host；状态unlocked时仅允许后续受信申请，不从保存的Allow恢复许可。每次进程启动或重新批准都须新的逐项明确同意、下述提交和独立`start app`／`start extension`。不带包选项的check-config只核对状态，不创建Host；显式`--packages`另构造临时未授权Host。两者均不创建grant，返回后释放本次lease，不作为服务存活期间的只读查询入口。

运行期仅已认证原stdin接受整体锁和逐项决定。整体锁定与解锁都先让原actor执行`lock authorization`：清除原Host grants及应用state/view、清空队列并发出在途取消，使旧结果的最终授权失败；显式存储构建若附着Store，还须同步关闭原生持钥连接，成功后保留目录lease。存储关闭失败明确拒绝且保持Host已锁，不补偿解锁。应用／扩展Deny只先撤销对应许可：AppHandle另清除state/view并取消扩展；存储单项不主动清state/view或取消扩展；扩展单项撤权只取消其投递，不改变主应用状态。任一能力决定仍遵守原Host的plugin generation，不能据此保留旧票据的提交资格。成功回复不表示worker已join、客户端已收到通知或同步执行被抢占，回收仍归原owner。随后控制owner仅在内存准备候选并输出：

```text
authorization_state_prepared <OLD_STATE_HASH> <NEW_STATE_HASH> <REVISION> <2144hex候选密文>
```

外部控制方必须先将候选密文及新当前摘要独立、持久保管，再回送精确`commit authorization <NEW_STATE_HASH>`完整行；该行沿原256字节含LF预算。**确认新期待必须先于本机文件提交。** 服务保留状态生命周期lease，但不持配置／检查点锁等待确认。没有完整确认不写状态；EOF、坏确认、后台退出及准备／提交错误终止控制监督并沿原停机／join收尾，不恢复已撤销许可或补偿解锁。逐能力Allow在等待期间尚未创建新grant，但原有有效grant可继续存在；不能把准备候选误称为已暂停或撤销整个Host。

持久逐项命令包括`approve app`、`approve record read|write`、`approve storage read|write`、`approve media`、`approve extension subscribe|read|invoke`，以及`revoke app`、`revoke record read|write`、`revoke storage read|write`、`revoke media`、`revoke subscribe|read|invoke`。`approve app`只选择AppHandle；存储读写属于原应用，各自按精确包摘要及capability绑定PermissionKey，不将所有非AppHandle能力路由到扩展，也不互相替代。approve只向原已准入manifest请求所选一项的新明确同意；未声明返回`authorization_permission_undeclared`，锁中拒绝`authorization_locked`，缺扩展返回`extension_unavailable`，确认EOF不生成候选。明确拒绝作为Deny处理：先交actor撤销，再准备、外部确认和持久提交；成功后返回对应`application_consent_denied`或`extension_consent_denied`。显式revoke直接走同一Deny流程。Allow先完成候选确认及持久提交，之后才交同一actor执行携带精确capability的`ApproveApplication`／`ApproveExtension`；应用Deny同样使用`RevokeApplication(capability)`，没有旧单权限管理类型兼容。Host按当前部署上限／锁位／代次建立900秒新grant；保存Allow不表示Host一定允许。actor已知拒绝返回原`control_rejected`且保留已提交决定，不回滚文件；回复超时或断开可能已经生效，明确失败并监督收尾。

确认后，控制owner在原目录lease内重新读取并认证精确旧状态及合法单步转换，再同步临时密文、原子替换状态、同步目录；替换尝试后的错误保守未知且退役该owner，不回滚、不自动重试。整体解锁只有文件提交成功后才交actor执行unlock，原grant和启用态仍为空；该动作不重新供钥或冷解锁附着Store。Allow仅批准选中能力，不启动或重放业务；Deny可使缺少必需能力的插件disabled，后续仍须新approve及独立start。`control_ok`只确认本次文件提交与对应Host动作的成功回复，不证明外部保管方已实际耐久或系统硬实时；持久决定的成功回复输出失败为`authorization_state_unknown`。业务登录会话、请求号和管理员部署上限分别保持原权威。

外部先写当前期待，使进程在确认后、文件替换前崩溃时，新期待与旧文件不匹配并拒绝启动；文件已新但最后应答丢失时也不猜测结果。这里只使用一份密文文件及外部保管的新期待和候选，不再增加可与该文件共同回退的第二本地检查点。显式恢复命令为`--recover-authorization-state CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_CONFIGURATION_HASH STATE_FILE OLD_STATE_HASH NEW_STATE_HASH`，须在原服务停止、lease已释放后执行。匿名pipe为32字节钥＋精确2144位候选密文＋EOF，不能带LF。先验证原签名绑定、候选完整认证、新hash和前驱；磁盘恰为old时只安装精确下一修订且对应单一决定的后继，恰为new时认证并同步原File／目录后确认，不重写；第三状态、无效状态密文或错钥均拒绝。成功完整输出`authorization_state_recovered <NEW_STATE_HASH>`、刷新且退出0；同步／安装／输出未知仍显式保留，不自动选择旧期待或重建文件。离线恢复只恢复持久选择，不能创建grant或执行业务。

离线状态恢复可显式使用受保护来源：`--recover-authorization-state --startup-provider PROVIDER_KEY --startup-credentials CREDENTIALS CREDENTIALS_HASH DEPLOYMENT_ID STATE_FILE CONFIG CHECKPOINT OLD_STATE_HASH`。新状态摘要只从完整认证的正常Startup快照取得，不再附ROOT／CONFIG_HASH／NEW_STATE_HASH或重新供应授权数据钥。完整参数数量、外部凭据摘要／部署标识和旧状态摘要先验；凭据／状态／配置／检查点实际目录按原规则分离。匿名pipe精确为192B、StateRecovery用途提供方响应＋2144位候选密文＋EOF，不带LF，离线模式只输出公开挑战，不输出密钥。原手工供钥是独立显式来源，受保护来源失败不回退。

读取仍核对外部整文件hash、固定Startup用途AEAD／规范及密钥角色；Recovery用途须先显式recover生成正常快照。消费原trust／stateID／statepin／opaque AuthorizationKey后，核验原ready检查点／签名配置、签名stateID一致及sealed管理员策略，再把候选交给唯一AuthorizationStateStore::recover。候选必须匹配快照内目标摘要及外部旧摘要，并满足原精确单事件前推；磁盘old安装、new认证同步确认、第三状态拒绝，原回执／unknown／同参确认保持。源凭据只读，解锁钥在凭据加载后释放，内部授权钥仅借原状态恢复，不返回裸钥。可选存储选择不会被此入口打开或更改，离线状态恢复不验证数据库可用性。

该入口将已封存的授权钥接入原状态owner，不新增恢复主体或新的current权威。恢复授权仍是受信外部解锁钥、独立当前凭据摘要／部署、旧摘要和候选的持有与选择，不是在线管理员proof。它不恢复Host grant、不解锁数据库或退役旧快照；恢复完成后正式服务继续原当前配置／状态认证、管理员证明及freshyes。系统提供方和全局防回滚仍另验。

已认证原stdin的精确命令`audit authorization`由同一控制owner核查当前历史。它沿原状态目录FD重新读取原目标、核对同一独立当前摘要、完整AEAD认证及规范重放，并与原内存状态逐项比较。成功只输出并刷新`authorization_audit <REVISION> <COUNT> 256 <CURRENT_HASH> <BASE_REVISION> <PREVIOUS_SEGMENT_HASH>`一行，分别表示累计修订、本段已提交事件数、本段容量、已核查当前密文摘要、段起始修订和上一完整段摘要；初始段上一段摘要为64位零hex，轮转后COUNT为0不表示没有早期历史；不明文输出事件、目标键或历史选择，不另设明文导出、文件、CLI模式、HTTP或SDK路由。查询不改文件、修订、grant、业务状态或线程所有权，也不通过actor授予权限。易失模式明确返回`control_rejected authorization_state_required`。读取、摘要、认证、重放或内存比对失败使状态owner退役并终止监督，沿原停机／join收尾，不用缓存伪装核查成功；仅格式合法的计数或普通status不能代替此核查。

停服后的受信加密归档命令为`--archive-authorization-state CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_CONFIGURATION_HASH STATE_FILE EXPECTED_STATE_HASH ARCHIVE_FILE`。先按原ready检查点／独立root与配置期待／签名核验持久绑定，供钥前核对归档父目录与状态、配置、检查点目录的实际dev/ino分别不同；钥只从匿名pipe读取恰32字节及EOF，机密管理员政策同样认证。随后加载原状态并持有其生命周期lease，固定按state→archive取得非阻塞锁；服务仍存活或其他归档writer占用时明确busy，不等待、不自动停服。归档目录及目标沿同一`private_file::Target`私有/euid/regular/单硬链接/最终symlink拒绝和4096B读取规则，不复制writer或依赖当前工作目录的默认位置。

归档重新核验当前独立摘要、完整AEAD、规范历史及内存一致性，只复制该次已认证的精确2144位密文ASCII字节，不输出解密选择、不重加密、不生成新状态或候选。目标不存在时用原create-only同步安装；已经存在时只允许精确相同且已认证的密文同步后确认，保留原inode／mtime。其他内容明确`authorization_archive_exists`，无覆盖、回滚或自动另选文件名。归档读取权限、目标、忙和不可用错误均有独立`authorization_archive_*`码，超大或编码错误为`invalid_authorization_archive`；原状态的错期待／错钥／完整性错误保留原码。目标安装尝试后的同步或成功输出失败保守为`authorization_archive_unknown`，清理失败另按原unknown_cleanup_failed规则报告；成功必须完整输出并刷新`authorization_state_archived <REVISION> <COUNT> <STATE_HASH>`并退出0。失去回执后只能由操作方显式重复同一命令，确认精确既有副本；不自动重试。

归档在全部成功／失败分支都不修改当前权威文件、外部期待或修订，不创建Host、grant、worker、listener或业务会话；新进程仍须新同意。归档副本不自动成为启动期待或恢复源，不能借旧副本恢复授权。该归档命令只提供加密保留，不解除本段256条容量、不提供完整备份恢复、跨副本全局单活或外部最新权威；跨段切换只能沿下述独立轮转协议。复制出的密文仍依赖原钥与绑定，产品失钥恢复与保留／删除政策另验。

lease与外部写前期待仅对当前受信控制方、本机协作owner和所选状态提供有限权威。程序不能证明控制方兑现保管承诺，也未提供独立根/钥/期待的系统保管、跨主机全局新鲜度或完整账号。当前段及保留的完整旧段共同覆盖本状态已提交管理员选择，事件顺序由累计修订确定；完整连续性需保留并核对各段；它不记录未提交／失败尝试、Host授予或执行结果、可信墙钟时间、业务成员ACL或每主体批准。PermissionKey是绑定原快照及能力的目标摘要，不保存可反解的原manifest；固定摘要核查不成为面向普通客户端的历史披露。业务`revoke session`／`revoke credential`仍由Sessions独立处理，不进入本状态；易失授权下应用／扩展revoke仍仅当前进程。文件I/O没有硬期限，断电／NAS耐久、完整同用户对抗与低配长期成本须另行验收；全部文件与凭据及外部期待共同回退仍不由本地AEAD解决。取舍见[ADR-0021](../../decisions/0021-persistent-authorization-lock.md)，当前轮转及实际验证见[归档／轮转记录](../../development/m2/authorization-archive.md)及[进度台账](../../development/progress.md)；[原持久锁记录](../../development/m2/persistent-authorization.md)保留当时证据资格，不改写旧结果。

### 停服跨段轮转与明确恢复

仅完整256条的段允许显式轮转；不足为`authorization_rotation_not_ready`，不生成候选或归档。当前控制owner、密钥、私有文件及目录分离规则不变，操作不创建Host、会话、worker或listener。

1. `--prepare-authorization-rotation CONFIG CHECKPOINT ROOT CONFIG_HASH STATE STATE_HASH ARCHIVE`沿原ready／签名／独立期待和持久绑定核验，再接收匿名pipe的恰32B钥与EOF，并认证机密管理员政策。状态owner在原lease下先创建或同步精确old归档，再生成新段候选，输出并刷新`authorization_state_prepared OLD_HASH NEW_HASH REVISION CIPHERTEXT`。current完全不变；准备输出失败为`control_io`，可能已保留归档但没有安装候选。重复准备可产生不同随机密文，调用方不得把后来候选静默当成此前已保管的候选。
2. 外部控制方先独立持久保管该候选密文及新当前摘要，再显式调用`--commit-authorization-rotation CONFIG CHECKPOINT ROOT CONFIG_HASH STATE OLD_HASH NEW_HASH ARCHIVE`。匿名pipe为32B钥后接精确2144位候选hex并EOF，无换行或额外尾随；钥和候选沿原有界输入读取，不进argv或临时明文文件。该入口也承担未知结果后的前推恢复，无自动重试或第二套恢复协议。

提交按state→archive取得两个非阻塞lease，完整认证archive为OLD_HASH的满段，并验证候选精确是其轮转：本段history为空、累计修订保持、基线完整继承最新锁位及所有已见目标选择和顺序，直接前驱及上一完整段摘要均为OLD_HASH。先同步旧归档，current只允许old或new：old沿原原子安装替换为候选，new再次认证并只同步确认、保持inode／mtime；第三状态明确拒绝。两个分支都必须核验旧归档和精确转换，缺失、损坏、错钥、错绑定或busy不因current已new而跳过。成功只输出并刷新`authorization_state_rotated REVISION NEW_HASH`且退出0；安装／同步或完成输出未知保留`authorization_state_unknown`，不回滚、自动补偿或删除归档。

轮转不是新授权决定，不递增累计修订；下次普通决定才加一。普通commit／recover只接受同段追加事件，不能安装轮转候选；初始化只确认真正初始状态，不能采纳轮转空段。准备到提交期间若另一次明确操作改变current，旧候选必须拒绝；不能覆盖第三状态。

两文件不构成原子事务：先有已同步旧段，才切换current。新段的有界基线使启动、audit和普通管理无需回放归档链；上一段摘要用于关联历史，不能代替外部独立最新期待、可信时间或保留政策。正常启动不依赖扫描归档，不从历史Allow恢复grant；核验全部历史连续性需调用方保留对应各段。不自动删除或遍历归档，不限定用户部署路径，不取得失钥恢复、断电／NAS或跨机器资格。

### 认证归档转存与源副本释放

离线命令`--transfer-authorization-archive CONFIG CHECKPOINT ROOT CONFIG_HASH STATE STATE_HASH ARCHIVE_HASH SOURCE DESTINATION`迁移一份明确指定的加密归档。所有hash在文件IO前严格解析；沿原ready／签名／外部独立当前期待／持久绑定核验，供钥前检查source与destination实际目录分别不同，且各自与state／configuration／checkpoint目录分离。钥仅从匿名pipe接收恰32B与EOF，机密管理员政策同样认证；不经Host、HTTP、worker或插件。

当前状态owner持原lease，固定按state→source→destination取得非阻塞目录lease，并沿原FD重新认证current；各路径显式传入，不扫描、自动改名或跟随最终目录／目标symlink。当前文件、期待、修订和grant不变。`ARCHIVE_HASH`为调用方独立指定的归档密文ASCII SHA-256；它选择本次迁移对象，不是新的当前期待，也不证明任意旧归档属于当前完整链。源、目标沿同一Archive角色私有/euid/regular/单硬链接及4096B有限读取规则，完整AEAD和规范解析后才处理内容。

- 源存在时，必须与ARCHIVE_HASH及原key／binding完整匹配。目标缺失则沿原create-only保存精确同密文；已有目标只接受精确同副本并同步，不重写inode／mtime，不重加密。其他目标内容明确`authorization_archive_exists`，源保留。
- 必须先同步目标文件及目录，才可释放源名。共享private_file的`remove_verified`只允许Archive角色，沿已持目录FD／原name重新核对entry与已认证File的dev／ino、regular、euid、单硬链接和私有mode，才unlink原name并同步源目录。身份变化或权限异常在删除前明确拒绝；从unlink尝试起错误保守`authorization_archive_unknown`，不回滚、重建源或自动重试。
- 源已缺失时，仍须读取并独立核对目标hash、完整AEAD及规范状态，重新同步目标文件／目录和源目录后才确认。源与目标都缺失明确`authorization_archive_unavailable`；错误目标／坏钥／坏绑定／损坏归档文件拒绝。源若变为第三内容也拒绝，不能只因目标正确便删除源。

成功必须完整输出并刷新`authorization_archive_transferred REVISION COUNT ARCHIVE_HASH`且退出0，revision／count来自被迁移归档。回执确认最终“目标是精确认证副本、源名已缺失”，不证明哪次调用执行了unlink。成功输出失败同样`authorization_archive_unknown`；操作方显式重复同一命令即可完成验证和确认，复用同入口，不另设恢复协议。安装目标后的失败可能保留两份精确副本；源已删后的失败可能只有目标副本，两种情况均不改变current或自动选择新期待。

最近完整段也可转存；轮转提交／恢复仍须显式传入新DESTINATION。原SOURCE缺失时继续明确拒绝，不自动查找新位置或跳过验证；新位置的精确归档可沿原commit_rotation确认。新进程仍无旧grant，freshyes／Host开始与最终复核保持。

转存仅释放已有认证同步副本的本地源项，不永久丢弃唯一历史，不提供物理安全擦除、自动过期、全链连续性或产品保留／删除政策。目标可为调用方明确选择的私有挂载位置，本机fsync不证明断电／NAS资格。同euid主动绕锁、祖先目录替换及最终pathname竞争沿既有威胁边界保留。离线操作短暂持两归档目录FD／lease，无新线程、轮询、常驻FD或每消息IO，固定密文格式、加密等级及版本保持。

### 受保护的完整历史核验

显式离线入口为`--verify-authorization-history --startup-provider PROVIDER_KEY --startup-credentials FILE HASH ID STATE CONFIG CHECKPOINT [ARCHIVE ...]`，专用`--help-authorization-history`说明格式并直接退出，不访问环境／文件。只接受正常Startup用途快照；供钥为Maintenance用途的精确192B提供方响应及EOF。先检查清单至多256项、公开hash／部署语法和各实际目录：全部归档同一私有目录，分别与STATE／CONFIG／CHECKPOINT／FILE目录分离；原凭据加载继续核验其余位置规则。不接受裸授权钥来源或Recovery用途快照；快照含存储选择时不打开引用或数据库。

凭据加载后仍认证原ready检查点、签名配置、签名stateID、sealed政策及外部期待选定的current。当前owner持原state lease，归档清单严格按最新完整前段到最旧给出，长度必须为`(base_revision-1)/256`。当前基线需要超过256档或调用清单超限，明确`authorization_history_capacity`；这是单次完整核验的工作预算，不限制既有轮转寿命，不截断或仅核验部分后声称完整。无轮转必须提供空清单。

有归档时按state→archive取得唯一归档目录lease并贯穿最终current复验；逐项沿同一实际目录私有FD读取，拒绝最终链接、非私有文件、非regular、多硬链接或重复inode，不扫描目录或跟随文件名推导链。每段期待只取自已认证后继的`previous_segment_hash`，沿原hash→AEAD→规范解析后检查前段恰满256项、后继base等于前段revision、完整有效选择及字典顺序／锁基线一致，最后到达base1及零前段锚。当前段可已有事件，其直接previous_hash不作为完整前段锚。轮转与核验共用基线检查，原轮转仍另要求空后继及直接前驱一致。只持原current有界状态、至多两份临时解码段及一个归档文件，无常驻线程／FD或正常启动历史扫描。

少／多段为`authorization_history_incomplete`，不同归档目录／重复文件为`authorization_history_invalid_target`，认证后的修订／满段／基线／终点不连续为`authorization_history_transition_invalid`；原hash、AEAD、权限、busy及文件错误保持原码。归档错误不退役健康current，current核验错误继续沿原规则退役。唯一成功行是`authorization_history_verified REVISION ARCHIVE_COUNT TOTAL_EVENTS CURRENT_HASH`，其中TOTAL_EVENTS为`REVISION-1`；无逐项选择、PermissionKey、密文或逐档摘要输出，写出失败为只读`control_io`。核验不改current／归档／期待／grant，失败后由操作方修复明确清单并重新核验，无提交或自动恢复语义。

该收据证明所选current关联的完整段链，不证明提供方身份、外部全局最新、可信时间、永久保留删除、原子跨owner备份或独立保管后端资格。备份集的明确文件保留和新目录重建见[存储记录](../../development/m2/storage.md#单文件加密备份与新目录重建)，原恢复／管理员proof／freshyes和Host开始／最终授权保持。

### 签名配置中的跨启动凭据撤销

由配置签发方在服务之外把目标主体的`credentialHash`明确置为JSON `null`，重新签发配置，并独立更新当前预期摘要。新进程在来源及摘要核对后，将其安装为既有`SubjectCredential.hash=None`，保留稳定ID、槽和管理目标；不新增第二份disabled标志或denylist。两个null合法，唯一性检查仅比较实际存在的两个校验值。原字符串状态继续有效，其他类型、缺失字段及字符串`"null"`均拒绝，没有宽松解析。

同一已签配置和同一独立期待在后续新进程重复加载，原凭据仍不能登录；摘要不符的旧可用配置在管理员挑战前拒绝。所有会话、Host批准和请求号仍按新进程建立，不恢复旧Cookie、proof或票据。被撤销主体仍可作为幂等`revoke session`和`revoke credential`目标；其元数据不授予登录权。即使两个业务主体都撤销，独立管理员仍可认证、逐项同意并启动管理，业务登录都拒绝。

恢复须由签发方明确提供新的高熵随机凭据校验值、签署新配置并更新独立期待；服务不从无效凭据配置初始化，不自动重启/重试或恢复旧秘密。该有限策略不保存历史已撤销凭据集合，无法从形式上证明恢复值未曾使用；受信签发方负责生成新随机值。

这是外部签发配置的跨启动拒绝策略，不是运行期`revoke credential`的持久提交机制。原命令的`control_ok`仍只确认当前进程失效。修改文件本身不影响已运行实例；操作方可按下节显式在线应用收紧策略，或正常停止后使用明确发布的配置和独立期待重新启动。两项不匹配时拒绝启动，不自动选择其中一方。外部期待/配置/检查点/程序一起回退、断电耐久及批准/撤销账本仍未解决。跨启动验证见[M2跨启动凭据撤销](../../development/m2/credential-revocation.md)。

2026-11-06，本机第一方范围内完成契约、身份实现、启动顺序、工具和文件所有权复核。回归通过 307 项 Rust 功能测试、1 项文档测试、56 项 SDK/Web 测试、109 项 Python 测试和 85 份 Markdown 检查。具体方法、原始日志及适用范围见[M2记录](../../development/m2/credential-revocation.md)；动态持久提交和崩溃耐久仍在Reviewed范围外。

### 签名凭据策略的在线应用

已认证管理员通过原受信stdin提交精确命令`apply credentials <64位小写hex的原payload SHA-256期待>`。期待必须由外部签发/控制方独立提供，服务不能从待读配置学习它。只读取启动时指定的原credentials及checkpoint路径，在会话锁外取得原两目录锁，先核对检查点为ready且root/hash匹配本次独立期待，再沿原8192字节、私有regular file、最终symlink拒绝和UTF-8规则使用启动原信任根验签、核对本次期待并校验严格schema。无第二条未验签加载路径，也不允许命令指定任意文件或新信任根。管理员身份和公钥必须与本次已认证管理员一致；不同返回`credential_administrator_changed`，须另行显式新启动认证。

候选必须包含相同的两个稳定主体ID，顺序可变，但不得改变现有slot/Engine映射。唯一Sessions锁内先完整检查两项，全部合法后才应用：当前非空hash只可保持同值或变为null；当前null只可保持null。更换主体返回`credential_subjects_changed`，换令牌或恢复任何已撤销凭据返回`credential_update_not_restrictive`，整批拒绝且不改verifier、session或close。此规则也覆盖原`revoke credential`造成的运行期撤销，旧可用配置即使签名与期待都匹配，也不能在本进程重新启用它。

保持原非空hash的主体不更换session、不发布close；候选null的主体复用原凭据和会话撤销步骤，发布原close且保留active登记给Lease释放，重复应用幂等。没有第二份运行认证表、actor邮箱命令、文件I/O持锁、线程或Host批准；Host开始/最终授权、业务状态/修订及requestFloor保持原有权威。输入仍受原256字节含LF预算；坏期待返回`control_rejected invalid_configuration_hash`，读取、验签、schema和全量预检错误均以`control_rejected <原静态码>`返回，运行状态保留，允许后续纠正配置文件与校验值。后台owner及输出失败沿原监督、停机与join；成功撤销后应答失败不回滚撤销。文件读取同步且只有字节预算，不提供文件系统I/O硬期限；读取期间控制线程不能处理quit或观察后台退出通知，操作返回后继续原监督。当前限于受信操作方控制的本机普通配置文件，不以此取得NAS文件系统故障期限资格。

`control_ok`仅确认本次核验的签名快照已应用到当前进程、撤销信号已发布；不表示连接join、磁盘发布已fsync、返回时文件仍相同或独立期待已被持久保管。此凭据更新路径不写配置、保存新pin、自动重载或持久化`revoke session`／`revoke credential`。外部发布方负责下文pending→配置→ready事务及当前期待的独立保管；文件在读取后再被替换不影响已应用快照，但下次启动仍必须独立提供预期的新摘要并重新完成管理员证明和Host同意。在线仅允许收紧不等于全局新鲜度；全局最新权威、凭据运行期自动持久撤销及断电资格继续开放。逐能力决定的受控持久提交另按上节执行。

2026-11-06在线增量按本机第一方范围受限Reviewed：核心、app及真实TLS/WSS跨职责只读复核完成；原完整计划311Rust功能＋1doc、56SDK/Web、110Python及86Markdown通过。具体旅程、源码/产物身份及边界见[运行中策略记录](../../development/m2/credential-updates.md)；文件发布耐久、持久权威和文件系统硬期限不在本次Reviewed范围。

### 独立检查点的初始化与读取

所有正常启动、预检、在线应用、发布、对账和恢复都必须显式提供`CHECKPOINT_JSON`，没有无检查点入口或自动初始化回退。外部仍独立提供签名根和单一期望摘要，检查点不能取代它们。检查点仅含公开公钥、摘要及状态，严格接受下列三者之一：

```json
{"phase":"ready","root":"<64位小写hex公钥>","hash":"<64位小写hex摘要>"}
{"phase":"pending","root":"<64位小写hex公钥>","oldHash":"<原摘要>","newHash":"<新摘要>"}
{"phase":"packages_pending","root":"<64位小写hex公钥>","oldHash":"<原摘要>","newHash":"<新摘要>"}
```

最多512字节，重复/未知/缺失字段、非法UTF-8或hex明确`invalid_credential_checkpoint`。ready的root/hash必须与独立期待完全一致，否则`credential_checkpoint_mismatch`；两种pending均使普通启动、预检、在线应用、再次发布及对账返回`credential_checkpoint_pending`，即使外部提交旧或新期待也不能绕过。`pending`只供原收紧事务恢复，`packages_pending`只供[停机包发布恢复](package-admission.md#持久部署的停机插件包发布)；恢复命令不得互相处理对方的未决状态，阶段或root／old／new不符为`credential_checkpoint_mismatch`。缺失或损坏不是空状态，不能默认继续。

`--initialize-credentials CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_CONFIGURATION_HASH`是不读stdin的显式管理操作。先核验并同步现有签名配置，再以不覆盖已有目标的原子创建安装ready并同步目录。已有任意检查点（含pending/坏记录）返回`credential_checkpoint_exists`，不替换。即使发生创建竞争，原子无覆盖安装返回EEXIST也只清理本次临时项并明确拒绝；清理失败单独报告。成功输出并刷新`configuration_initialized <EXPECTED_CONFIGURATION_HASH>`后退出0；可能安装后或成功输出故障保守返回`credential_publication_unknown`，不能自动重试或回退。

两个最终父目录必须是不同实际dev/ino的私有目录，均由当前有效UID拥有；最终目录symlink拒绝。先检查点、后配置，以各自唯一目录File取得非阻塞独占锁；任一busy为`credential_publication_busy`，不等待、不反向加锁。目标为本UID拥有、group/other mode零、单硬链接的regular file，最终symlink/FIFO/目录拒绝；所有目标读取、临时创建、安装及自有项清理均相对原目录fd。检查点路径/权限/同目录错误为`credential_checkpoint_invalid_target`，目录或读取系统故障为`credential_checkpoint_unavailable`。写操作的配置目标条件错误为`credential_publication_invalid_target`。不引入独立锁文件、第二份运行认证表或常驻轮询；目录锁只串行协作方，不能限制同用户绕锁、祖先替换或ACL访问。

### 签名凭据策略的持久发布

`--publish-credentials CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_OLD_HASH EXPECTED_NEW_HASH`接收原签发器生成的预签封套及EOF，stdin必须FIFO，不接收种子或原始令牌。独立旧/新期待的语法先校验，最多8192字节输入读完后才加锁；第8193字节立即拒绝，不等EOF。`publication_input_requires_pipe`、`publication_input_unavailable`和`invalid_publication_input`保留；预算内读取仍等待EOF，没有I/O硬期限。该入口不读取端口/TLS、不创建认证挑战、Host/worker或监听。

在固定顺序的两目录锁内，先核对ready旧root/hash和磁盘旧签名快照，再用原root及新期待验证候选，复用同管理员、两个稳定主体及单向收紧规则。通过后严格按三个持久步骤执行：写入/同步并原子安装pending及同步其目录；写入/同步并原子安装新配置及同步其目录；写入/同步并原子安装ready新摘要及同步其目录。每次只清理自己成功创建的随机0600临时项，碰撞项及其他owner的`.pending`不扫描、不删除。

pending安装前失败沿原配置错误或明确文件错误返回；pending安装一经尝试，后续配置/检查点安装、同步或输出失败均保守保留`credential_publication_unknown`（清理失败保留相应unknown清理码）。不得回滚ready旧状态、自动重试或自动采纳当前文件的摘要。只有完整输出`configuration_published <EXPECTED_NEW_HASH>`、刷新成功且退出0才是已确认成功；可能有部分甚至完整可见行的失败退出仍为未知。普通入口遇到pending保持拒绝，由下文显式恢复处理。

发布器不拥有签发种子、独立最新期待或运行中额外撤销。成功不自动在线应用、刷新会话/Host批准或推进外部期待；操作方必须把应保留的运行期撤销纳入候选，否则在线apply继续拒绝。初始化和事务仅确认本机文件/目录同步调用成功，不声称断电、控制器缓存、NAS、跨主机或文件系统硬期限资格。

### 发布结果未知时的显式对账

`--reconcile-credentials CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_OLD_HASH EXPECTED_NEW_HASH`不读stdin。只接受ready，且root/hash须匹配预留旧或新期待之一，再校验当前签名配置、同步同一配置/检查点File及目录。完整输出为`configuration_reconciled old|new|same <匹配摘要>`并退出0；两期待相同才为same。同步或成功输出故障为`credential_reconciliation_unknown`。

对账不改变文件、不处理pending、不自动推进独立期待、应用、重试或清理临时项，也不证明指定发布尝试的来源/次数或全局新鲜度。ready旧但磁盘新仍拒绝，不能用双期待放宽检查点绑定。pending必须转入显式恢复；坏记录需要事前保留的候选文件及外部可信处置，不能猜测当前权威。

### 未决发布的显式向前恢复

`--recover-credentials CREDENTIALS_JSON CHECKPOINT_JSON TRUSTED_BOOTSTRAP_KEY EXPECTED_OLD_HASH EXPECTED_NEW_HASH`沿原FIFO/8192字节规则接收预签新封套。所有可以成功恢复或确认的分支都验证该必需候选，缺失或无效的候选会导致验证失败；非法检查点/错误root或pins仍先拒绝。只接受精确匹配原root和预留old/new的pending，或已经匹配新期待的ready。错误pins/root、坏候选、磁盘不在旧/新期待内、坏记录及ready旧但old≠new均拒绝，不猜测或修复。

pending分支在全部文件与收紧规则验证通过后先同步原被读pending File及其目录，确认上次可能未知的pending安装，再允许继续。磁盘旧时安装并同步新配置，最后提交ready新；pending且磁盘已新时同步刚核验的同一File及目录，再提交ready新。已经ready新时只核验并同步原配置和检查点后确认，不重新发布或改变inode；old==new同样处理。成功完整输出`configuration_recovered <EXPECTED_NEW_HASH>`、刷新并退出0；安装/同步/输出不确定仍`credential_publication_unknown`。不恢复旧策略、不扫描未知临时项、不自动应用到正在运行的实例。

启动检查点门槛只适用于每次读取：已经运行的实例不因离线配置发布进入pending而自动冻结会话；配置/检查点没有后台轮询或常驻锁，独立持久授权状态的生命周期lease按下节维护。运行期`revoke credential`仍仅当前进程语义，尚无自动持久撤销账本。整个配置、检查点及外部期待一起回退仍超出本地证明能力；本地ID/计数不能证明全局最新。协议与实际取证见[检查点记录](../../development/m2/policy-checkpoint.md)；既有单文件发布/对账结果保留在[历史发布记录](../../development/m2/credential-publication.md)，不外推为新事务资格。

2026-11-06检查点增量按本机第一方范围受限Reviewed：核心/app、Rust CLI及Python实际TLS调用方分工实现并交叉只读复核，328Rust功能＋1doc、56SDK/Web、115Python及88Markdown随原完整计划通过。源码/产物、沙箱失败及获准重跑、实际恢复旅程和未验收范围见[验证记录](../../development/m2/policy-checkpoint.md)。构造的中间状态不等于SIGKILL、同步失败或断电资格，完整账号/自动持久批准撤销及全局最新权威保持开放。

### 启动配置来源认证

2026-11-06，M2 来源认证通过本机两主体范围的契约评审和完整回归。EINTR、底层 read 和 PTY 的动态行为仍待验证。实现采用现有ring0.17.14标准Ed25519；实现、来源、验证及受限评审见[M2引导记录](../../development/m2/bootstrap.md)与[ADR-0015](../../decisions/0015-bootstrap-source.md)。`TRUSTED_BOOTSTRAP_KEY`是操作者独立注入的32字节公钥，以64位小写hex显式传入argv；不从待验文件读取或默认生成可信根。`EXPECTED_CONFIGURATION_HASH`同样必需，为受信启动方独立提供的当前原始payload UTF-8字节SHA-256，以64位小写hex传入；不得从本次待读文件自动计算、默认采纳或失败重置。两项合为唯一`BootstrapTrust::from_hex(root, expected_configuration_hash)`，无仅公钥加载旁路。启动绑定保持原期待；更换管理员、主体或令牌须独立签发新配置、更新预期摘要并显式重启。仅凭据收紧可按前节提交独立新期待显式在线应用，不修改启动参数或持久保管新期待；缺失/损坏不得初始化、覆盖或回退。

文件只接受严格`{"payload":"<原始UTF-8主体JSON>","signature":"<128位小写hex>"}`。先检查外层重复键、未知字段、类型及8192字节预算，再检查解码后payload的4096字节预算与签名形状；验证`b"Ekdys bootstrap configuration\0" || payload.as_bytes()`成功后，只计算一次原payload的SHA-256并与独立预期值核对，匹配后才解析主体；同一摘要移交原管理员挑战，不重新读取配置或建立第二份权威。签名覆盖原始payload字节，不重排字段、删空白或重新序列化；外层JSON的等价转义不改变解码后payload。待验证配置不能自选根。非法公钥为`invalid_bootstrap_key`，预期摘要编码无效为`invalid_configuration_hash`，封套/编码/预算错误为`invalid_bootstrap`，密码学不匹配为`bootstrap_verification_failed`，签名有效但摘要不符为`bootstrap_configuration_mismatch`，来源和期待均通过但无效的主体配置为`invalid_credentials`、部署政策schema为`invalid_authorization_policy`；文件错误仍沿原静态分类。所有拒绝均先于管理员挑战、同意、插件加载、worker和监听。

显式`--sign-bootstrap`只接受stdin中原始32字节种子后接最多4096字节合法主体payload及EOF。适配层直接读入固定零化缓冲。Unix 借用原 stdin 描述符并处理 EINTR。独立签名只接受 FIFO，工具使用匿名管道。Windows 只接受当前用户私有、直接启动者创建并传给子进程的本地单向异步字节管道客户端端点。普通文件、终端及任何未通过管道校验的输入在读取前以`signing_input_requires_pipe`拒绝。读取故障为`signing_input_unavailable`；空/短/超4128字节及坏UTF-8为`invalid_signing_input`，合法长度内坏主体仍`invalid_credentials`。第4129字节立即拒绝，不等EOF；预算内调用须由发布方关闭写端。Windows 启动者保留写端直到子进程校验端点并读完已提交的字节，再关闭以交付 EOF。启动者同时监督子进程退出，避免写端排空无限等待。签名入口没有读取硬期限。只输出并刷新单行`{publicKey,signature}`，不输出种子或payload，输出故障仍`control_io`。错误参数/help在读取前返回，签名模式不读取端口、TLS或配置、不创建插件/worker/listener。仅发布方可调用该模式；服务正常/预检路径不接收种子。

Python供给工具在内存生成随机种子，通过匿名管道调用签名模式，同一5秒业务期限监督输入/输出与直接进程退出，原owner随后独占进程组回收（清理不构成内核级5秒硬期限），输出最多256字节。签名成功后才原子写0600封套，失败保留旧文件且不启动服务。输出公钥仅供操作者独立传给后续启动，工具同时生成与使用它只证明本机合成流程，不证明生产部署的独立根保管。自有Rust缓冲在正常析构清零；ring内部展开钥、CPython不可变bytes、OS副本及异常终止不取得全部擦除保证。

[当前配置核对](../../development/m2/configuration-pin.md)在独立期待保持当前的前提下拒绝同根旧签配置及任何不同payload。外层JSON排版不影响已解码payload；原payload空白变化也须更新签名和预期摘要。它不建立独立期待的持久保管或全局最新权威：攻击者若能同时回退文件及启动参数/程序，仍可选回旧期待；运行中修改外部期待也不热撤销已运行进程。配置签名、摘要和管理员证明分别校验来源、调用者指定内容及本次私钥占有，不能替代完整持久授权、MFA或加密存储。签名元数据不是业务机密数据的明文存储许可。

2026-11-06当前配置摘要增量按本机第一方范围受限Reviewed：核心、CLI/工具分工及相互只读复核，真实A/B管理员/凭据轮换与旧配置拒绝、完整基础回归均通过，见[验证记录](../../development/m2/configuration-pin.md)。期待的独立保管及持久撤销仍在Reviewed范围外。

### 单一配置管理员的启动认证

M2 控制接口已在本机单一配置管理员、两个业务主体和受信本地通道范围内完成评审。完整回归和 debug 双 Web 管理流程通过。实现与验证维护于[M2控制认证记录](../../development/m2/control-auth.md)，取舍见[ADR-0016](../../decisions/0016-control-authentication.md)。已认证payload必须明确包含一个`administrator`，只接受精确`{id,publicKey}`；ID属于独立`administrator:`命名空间，总长最多64字节，后缀与主体相同的有界ASCII小写字母/数字/点/连字符规则。管理公钥为32字节/64位小写hex，必须不同于配置签发根；缺失/重复/未知/无效管理员字段、旧仅subjects payload或复用根均`invalid_credentials`，不创建默认管理员。业务subject、浏览器Cookie或插件声明不能取得管理角色。

`BootstrapConfiguration`唯一验证封套并解析管理员/业务主体，`into_parts`将业务凭据移入原Config→Sessions，将仅含管理员ID、公钥及原payload SHA-256的`ControlIdentity`移交`ControlChallenge`。Config/Sessions/Engine不保存管理员私钥或第二份管理认证状态。正常启动在TLS配置准备成功后、包读取/同意/worker/listener之前，以ring系统随机源产生32字节nonce；失败`control_random_unavailable`。向stdout输出并刷新唯一`control_challenge <JSON>`行，JSON精确为`{administrator,nonce,configurationHash}`，后二者为64位小写hex，摘要为原已验证payload UTF-8字节的SHA-256。挑战只能消费一次；验证成功后原ControlIdentity转移到管理流程，仅保留公开绑定用于核对在线策略，不复制管理员或挑战状态。

同一原有受信stdin只接受`authenticate <128位小写hex签名>`完整行，仍受ControlInput的256字节含LF预算与编码/EOF规则。签名消息为`b"Ekdys control authentication\0" || nonce[32] || configurationHash[32] || administrator_id_length[u8] || administrator_id_ASCII`，固定用途域及长度绑定管理员和本次配置。错误前缀/签名形状`invalid_control_proof`，验证失败`control_authentication_failed`；任何失败结束启动，无重试或降级。空EOF正常停止且不初始化后续组件；短残行/坏编码/超限仍沿原输入错误。成功输出并刷新`control_authenticated`后才允许原逐项yes和管理，认证行后的预读确认仍须在各原提示输出成功后消费，不把预读视作提前批准；输出故障仍`control_io`，不隐式批准。重启生成新nonce，旧proof拒绝，不复用前进程认证或Host批准。预检只验证配置，不输出管理员挑战、不读认证或授予权限。

显式`--sign-control`与`--sign-bootstrap`共用受信输入适配和固定零化缓冲，stdin为32字节管理种子后接至多512字节严格挑战JSON及EOF。通用输入错误为`signing_input_requires_pipe`、`signing_input_unavailable`及`invalid_signing_input`，不保留旧输入错误别名。挑战JSON严格字段、ID和hex形状，错误`invalid_control_request`；第545字节立即超限拒绝，不等writer关闭。成功只输出单行`{publicKey,signature}`，其中signature才作为authenticate proof；签名库错误`control_signing_failed`，输出错误`control_io`。模式/参数在任何输入读取前检查，不读端口/TLS/包，不创建服务。单独派生公钥可签本地合成合法挑战，不产生管理员认证或任何许可。

Python供给者只在内存持有本次管理员种子、公钥和原payload摘要；配置文件只含公开身份/校验值/公钥/签名。仅对其自行创建且独占控制管道的服务进行握手，先严格核对挑战字段、管理员ID及同次原payload摘要，签名输出公钥也须匹配，认证成功后才发送四项yes。管理种子不挂在长寿命ServerProcess实例上，不放argv/env/文件/报告。每次签名的交换/直接退出受同一5秒业务期限监督，原owner独占失败后的组/管道收尾；不称内核级硬期限。

这是单一配置管理员本次启动的私钥占有证明和原本地通道准入，不是完整账号管理、MFA、抗钓鱼、跨通道绑定或持续再认证。已认证受信通道被接管仍可发管理操作；同根旧配置由必需外部当前摘要拒绝，但独立期待保管及持久撤销权威仍未实现。成功认证不能代替用户逐项批准、Host授权和最终复核；不增加HTTP/浏览器/插件管理入口，也不恢复旧票据、会话或持久许可。

非浏览器合成参考以认证HTTPS的POST `/session`提交精确JSON `{"credential":"<原始令牌>"}`；仅此请求体可携带引导令牌。根必须为对象，唯一必填字段为字符串credential；拒绝数组、未知／重复字段、非字符串值、坏编码及尾随内容，合法JSON转义仍可使用。服务端先检查原始令牌规范形状，再计算同一用途摘要，与当前仍有效的摘要作常量时间比较；错误令牌/摘要自身不改变任何现有会话。成功颁发独立随机32字节会话，绝对寿命900秒，不滑动延长；一个主体重新登录吊销旧会话与旧连接。Cookie为`__Host-ekdys_session`，`Secure; HttpOnly; SameSite=Strict; Path=/`，无Domain。POST `/logout`吊销并清除Cookie；断连不延长会话，重新连接重新认证，过期连接关闭。两个独立非浏览器参考上下文验证两个主体，不共用会话令牌。

HTTP原始输入及头值、登录正文／凭据、生成会话的随机字节、会话表中的令牌和含Cookie的自有响应缓冲由各自Zeroizing owner清理。读头使用固定8192B暂存，不在秘密进入后扩容；正文先按已核验的最多1024B一次分配，凭据直接解析到类型化owner，不创建通用JSON树。令牌／Cookie及供给TLS前的响应头均在加入秘密前预留完整空间。WebSocket只转移其仍需的原始预读字节，已解析头值在转移时释放，原始缓冲在最后一段读出后清除并释放；预读帧和后续帧仍按原预算计费。会话表是认证权威，Lease持有本次连接登记、原到期时间与关闭信号；清理不增加grant、延长TTL或改变退出／join职责。原始登录请求及会话令牌仍会在获准处理的内存中存在；serde_json转义暂存、rustls／tungstenite内部和编译器／系统副本不在此自有缓冲清理保证内，不承诺全部清零。实际验证见[M2主体记录](../../development/m2/subjects.md#登录与会话秘密的临时所有权)。

受信stdin提供精确命令`revoke session <subject-id>`，按完整配置ID撤销执行时该主体的当前会话。管理入口直接调用网络模块的窄SessionControl，不向actor/Engine传递会话状态，不增加HTTP管理路由或插件能力。SessionControl只持原会话表的Arc和同一Mutex；在锁内发布目标active连接的原close信号并清空session，保留active登记，由原Lease按连接编号释放。另一主体、Host插件授权、应用状态/修订及主体requestFloor均不修改。不存在或已过期的会话也可幂等撤销；完整ID在同一会话锁内查找并失效；健康锁下未知ID返回`invalid_subject`且不改任何槽，锁失效优先`session_lock_failed`，旧数字命令拒绝，不恢复认证。Lease继续按捕获槽及connection释放，不通过ID重查误清新连接。

受信stdin另提供精确命令`revoke credential <subject-id>`，在同一会话锁内移除对应引导凭据，再执行同一会话撤销步骤；此后本进程拒绝该凭据的新登录，返回与其他无效凭据相同的401，不输出秘密或主体状态。不增加第二份认证状态、HTTP管理路由、插件权限或重新启用入口。重复撤销幂等，非法主体与失效锁明确拒绝；另一主体、Host授权、应用状态/修订及requestFloor保持各自原有权威。

命令成功返回`control_ok`，只确认对应撤销已生效及已有连接的关闭信号已发布，不表示线程已退出／join或客户端已收到Close。失败返回`control_rejected <静态错误码>`；输出失败仍由管理入口按`control_io`失败停机，不回滚已生效的撤销。登录、注销和两类管理撤销以同一会话锁内的先后顺序生效；`revoke session`保留引导凭据，允许显式重新登录，`revoke credential`同时停止其后新登录。撤销前已生成的登录成功响应仍可能迟到并设置旧Cookie，但该token已无服务器会话，后续认证拒绝；不回滚响应或已交付内容。stdin不控制客户端令牌副本；旧令牌在服务器认证失效，客户端须按断线／结果未知流程显式恢复。旧Lease释放前的新WSS继续沿原有限等待/409规则处理。

受信stdin命令的凭据撤销仅存于当前进程，不是持久主体封禁、凭据轮换或撤销账本。操作者恢复服务前须重新生成随机令牌并替换启动文件中的对应摘要，由签发方签署新配置、独立更新当前预期摘要，再以新配置显式启动；外部期待保持当前时旧配置拒绝，若同时回退旧期待与旧配置仍会重新启用旧令牌，程序尚不能验证新值与所有历史秘密不同。撤销移除摘要，不声称清除已经交付的原始令牌或运行时全部副本；TLS私钥PEM及正式供钥保管仍独立开放，见[参考环境与信任边界](../../development/m1/reference-boundary.md)。

已进入计算的公开input／data／event／upload请求将原close和会话到期纳入借用的取消信号，由原执行器检查点协作观察；最终授权及交付／提交前检查仍保留，见[公开请求寿命与取消](events.md#公开请求寿命与取消)。撤销后在提交前观察到关闭时返回`session_closed`并保留未提交的原状态；已成功COMMIT或提交未知不能改写为取消拒绝，已交付内容及已接受扩展事件不回滚。管理成功不提供并发撤销与最终提交的原子事务或硬实时停止保证；网络I/O及回收继续由原owner和预算负责。

受信stdin还可用`approve app`、逐项`approve record read|write`、`approve storage read|write`、`approve media`或`approve extension subscribe|read|invoke`重新展示同一已准入实例的对应权限并请求新的明确同意。AppHandle与存储两方向分别批准；易失模式对某次新申请明确拒绝不会撤销此前仍有效的grant，持久模式按上文记录Deny。存储决定不主动改变应用state/view，但仍使原Host该plugin的旧票据失效；其余单项决定、保态／投递恢复及错误语义见[事件契约](events.md)。这些动作不创建／续期会话，不改变Cookie、引导凭据、连接身份或主体requestFloor；仍须独立有效会话才能访问。等待确认沿原有界输入及两个owner退出端点监督，页面与HTTP不提供审批入口。

显式Unix/sqlcipher的`--serve`可最先附加`--storage REFERENCE HASH`，由原控制owner固定存储引用（数据库可尚未创建），再通过显式`create storage`／`open storage`／`unlock storage`提示匿名管道供32字节root；完整格式、目录及未知收尾见[存储契约](storage.md#服务运行期的受控供钥)。默认构建拒绝该前缀，`--check-config`不接受；stdin的存储approve／revoke仍不供钥或开库。原Engine继续只持同一Host，附着库至多一个；已准入应用可经SDK／认证WSS选择受控记录读写，或显式发布／查询独立持久事件日志，不获得路径、SQL、连接或钥，不提供新增HTTP数据库路由或普通事件自动持久化。数据及持久发布回执只交原请求连接；数据库提交不改变原事件`memory_accepted`的内存语义、不隐式产生公共事件或广播。正常actor结束时尝试原扩展清理及显式关闭附着Store，错误按扩展优先、再存储返回；异常析构不被称为确认关闭。根及独立期待保管、DEK轮换、备份恢复和正式平台供钥继续按各自门槛验收。

受信stdin的只读`status`投影应用与扩展的生命周期、当前调用前提、应用执行耗时统计及拒绝次数，字段和错误优先级见[事件契约](events.md#受信管理状态查询)。查询不读取或改变会话、Cookie、连接身份、主体floor和引导凭据；资格检查通过不表示会话有效，没有HTTP、页面或插件查询入口。

仅允许`Host: localhost:<实际端口>`；所有路由按本文入口规则拒绝浏览器标头。无跨源API、CORS、凭据URL或HTTP管理路由。WSS独立校验会话令牌与期限，主体只由受信会话得出；没有获准设备证明的当前参考API不提供正式客户端准入保证。拒绝查询参数、未知方法／路由、重复头、Transfer-Encoding、歧义Content-Length和未知JSON字段，每连接仅处理一次HTTP请求。

HTTP头解析失败明确返回400；普通GET非升级路由仅拒绝请求头预读进head.raw的尾随数据，WebSocket升级后的字节交握手/帧处理。登录在读取声明长度的正文后，必须额外检查rustls已经解密并缓冲的明文字节；请求头预读或随后正文读取留下的尾随数据均在JSON/凭据校验及会话替换之前拒绝，不设置Cookie、不吊销原会话或发布原连接关闭信号。此检查只借用已解密缓冲，不读取socket、不等待EOF或额外字节；完整合法正文可以立即进入正常登录。`POST /logout`仅允许空正文（无Content-Length或为0）：非零声明长度或请求头读取时已缓冲的尾随字节，均在Cookie校验、会话锁与注销副作用之前返回400，不吊销会话、不发布连接关闭信号、不清除Cookie。每连接只处理一个HTTP请求；不承诺检查尚未解密的TLS记录或处理后才到达的数据，不称请求流水线或走私防护的完整验证。

读取头/体的 TLS、I/O、EOF 或绝对期限失败保持连接错误，不伪装为请求拒绝。HTTP登录仅凭据不成立返回401；登录的随机源/速率锁故障及登录/注销的会话锁失效返回固定503，响应不透露内部错误代码，受信owner保留错误终态。WSS升级或已升级连接的会话锁故障沿静态连接错误关闭，不写HTTP503。合法空正文注销先检查Cookie形状，再在取得会话锁后按当前单调时间核对会话与期限；缺失/非法Cookie不接触会话锁并返回401，合法形状Cookie遇失效会话锁仍503，原错误优先级保持。构造并写出响应之前释放全部会话/速率锁，失败响应同样不在锁内执行网络 I/O。

握手时由 Sessions 核验 Cookie 并占用当前主体的连接槽。握手后连接租约只保存主体槽、连接代次及原到期时间；Sessions 在已有会话锁内复核活动代次、关闭信号及当前到期时间。旧租约释放时只移除自己登记的代次。仅在 Connect 成功入队后，租约才在退出时尝试发送对应的 Disconnected。握手或登记入队失败时直接释放槽。

客户端正常发送 WebSocket Close 后，服务端发送并刷出 Close 应答，再释放连接 lease 与出站队列；应答仍受 250ms 写期限约束，实际写失败保持错误。会话锁失效时，lease 析构只借用失效锁内的状态清理自身匹配的活动连接，不清除锁失效标记，不恢复认证。连接 owner panic 是宿主内部失败：listener 停止接入、设置停机标志并 join 全部 owner，向入口返回静态错误；普通协议/认证拒绝只关闭相应连接。

| 资源 | 验证上限与失败 |
| --- | --- |
| TCP owner | 同时 8，含握手/HTTP/WS；满载立即关闭；线程退出后 join |
| TLS＋HTTP 头 | 绝对 3 秒；头 8,192 字节、32 项；失败关闭 |
| HTTP body | 1,024 字节；绝对接收期限；拒绝超限 |
| 登录尝试 | 全局每秒 8 次，满载拒绝；总连接接收同样有速率限制 |
| 会话／在线 WS | 2 会话，每主体最多 1 条活动 WS；重新登录吊销旧会话/连接，同一有效 Cookie 的第二条活动连接拒绝 409 |
| WS frame／message | 客户端入站各16,384字节；服务端完整出站消息24,576字节；不接受binary，超限关闭；两个方向的预算独立 |
| 每活动 WS 输入 | 固定一秒窗口Text与Ping/Pong共享最多32条，超过关闭；Binary直接拒绝，Close独立有界应答并结束owner，不进入该计数。分片受帧/总消息字节限制，重连另受全局每秒8次接入保护，无无限缓冲 |
| 每活动 WS 入站字节 | 独立固定一秒窗口最多 262,144 字节 TLS 解密后的 WS 字节，含帧头、掩码、控制消息及空分片；超限关闭，不缓存重试。与完整消息数、单帧/消息大小同时约束，不保证 32 条最大消息可在一秒内全部接受 |
| actor 邮箱／连接出站 | 分别32／8个；接收业务消息前预留actor位置，满载时继续发送已有结果并有界等待，不消费新业务帧；慢端出站队满关闭，不能阻塞其他主体 |
| 网络读写 | Unix出站入队通过无正文的本地通知唤醒底层读取；25ms仍为停机/撤权检查的最大等待窗口，写期限250ms，owner收尾join |

受信管理仍使用独立容量8的原同步通道，不占用容量32的业务邮箱；唯一管理发送端在请求成功发布后，使用业务邮箱的既有合并唤醒谓词通知actor。普通收件和只等待计算完成的路径都观察该谓词，先到的通知保留；成功唤醒不消费业务命令、不创建新授权、不证明管理动作已执行。满队列／断连保留原请求及取消／unknown语义，actor在下一轮先检查管理，再处理业务。管理唤醒不增加线程、FD或第二份命令队列。

没有计算或扩展待办时，actor的条件变量等待采用最多25ms的原子停机／会话状态复核窗口；业务入队、管理发布及计算完成均可立即结束该等待，不规定最少睡眠，也不把窗口当请求延迟预算。存在计算或扩展待办时仍保留最多5ms检查，出站背压的原5ms复核保持；请求开始及敏感提交／交付仍独立核验身份、授权、连接和原绝对期限，延长空闲复核窗口不能允许过期请求执行。实际调度受OS影响，不提供硬实时停机保证。

宿主收到完整WebSocket控制消息并通过消息速率检查后，在显式flush前为本次应答重新设置250ms写预算；Close应答沿用同样的独立写窗口。此前读取分片所耗时间不占用这次显式控制应答的窗口，最终socket写仍受会话绝对期限、连接撤销和停机检查约束。该规则不延长会话或读取期限，也不覆盖rustls读取过程中为TLS自身控制数据执行的内部写入。

WS字节预算由原连接I/O owner在HTTP预读与tungstenite之间维护，不解析第二套帧。仅已验证HTTP头的`head.end`字节豁免；预读缓冲中的后缀和之后TLS返回的明文字节同样计数，升级握手仍由成熟库校验。每次底层读取至多取得当时剩余额度加一个探测字节（另加尚未消费的已验证HTTP头），成功返回时按当前单调时间归入窗口。恰好达到预算仍可空闲，空缓冲读取、EOF和WouldBlock不算超限；只有实际额外数据才拒绝，超限批不交给WS parser。超限状态在该连接不可恢复，外层明确返回`input_byte_rate_limit`并只计一次`inbound_byte_rate_rejected`，原lease、出站队列和线程owner负责收尾。不会因重新解析、分片或TLS读取超时刷新同一未到期窗口。

该预算限制的是WS入站解析字节，不计TLS密文或TLS内部控制记录，不是CPU硬配额，也不保证整次rustls读取最多25ms。固定窗口边界可出现相邻两个窗口的突发；连接绝对期限、停机/撤销检查、原消息速率及接入保护仍独立有效。当前256KiB为受控第一方参考预算，正式业务/低配数值仍须实际取证。

每次连接主循环调用`ws.read()`前，由同一入站字节owner建立32KiB读取工作额度。额度统计此次实际交给WS parser的新字节，涵盖HTTP预读后缀及TLS已解密缓冲，不依赖Unix通知或新TCP读取；用尽后在继续读取之前返回`WouldBlock`，由原循环先处理出站、会话及背压，再建立下一轮额度。握手保持原规则；每秒字节窗口、消息计数、会话／操作期限及未完成分片不因让出或新一轮而重置，超速仍为终止错误。无需重复帧解析、正文复制、计时器、线程或额外队列。tungstenite已缓存的至多16KiB读取字节也可能在本轮被处理，故32KiB不是单次调用处理全部字节的硬上限，更不等于CPU／墙钟或整进程内存硬配额。验证结果见[进度](../../development/progress.md)。

Unix WebSocket出站仍只有原容量8的唯一队列；先在同一队列锁内提交值、计数及尚未观察的通知标记，释放队列／计数锁后才向专属非阻塞UnixStream写无正文通知。该次通知只临时共享原写端，不复制FD、正文或建立重试队列。通知缓冲已满表示已有唤醒待处理；其他通知写失败封闭该队列并释放写端，由EOF及原接收owner完成终态观察。发布前已关闭或满队列明确拒绝并归还值；发布后的通知失败不能回滚已接受值或伪称未入队，入队成功只确认队列接受，已接受值仍计入出队或显式丢弃，业务提交及网络交付各按原回执判断。最后Sender关闭通知写端；通知读端由原连接Socket独占，TCP及两端描述符随各自owner回收，没有额外线程。

只有rustls实际需要底层TCP字节时，Socket才等待TCP与该通知读端；通知到达每次最多读取64字节，并以WouldBlock回到原连接循环消费出站队列。通知EOF同样先回到队列，在连接仍有效时按原规则消费已入队值后观察Disconnected，不因通知EOF提前丢弃值；撤权、停机和期限仍可先终止连接。失效描述符、poll及真实通知读取错误明确终止连接，不静默回退。该通知不改消息/队列/速率预算、TLS/WS半帧状态、会话期限、close/shutdown优先级或每轮最多8条的发送边界；原25ms检查窗口及250ms写期限保持。非Unix库编译保留既有读取路径，未新增该目标的运行资格。

WSS应用封套当前为version:1，未知／旧封套拒绝且不明文回退；TLS、会话及浏览器拒绝规则保持。普通`kind:"input"`及其`result`按[事件契约](events.md)确认内存提交；`kind:"data"`及`data_result`按[公开数据调用](storage.md#插件选择的公开数据调用)确认所选记录读取或持久COMMIT；`kind:"event"`及`event_result`按[持久事件发布与查询](storage.md#持久事件发布与查询)确认独立日志提交或查询，不确认普通应用state／view持久化或投递。`kind:"upload"`及`upload_result`按[有界上传契约](storage.md#有界暂存与一次提交的分段上传)区分暂存与最终持久COMMIT；暂存回执不确认数据库更新。新增格式与错误分类仅在存储契约维护。网络收到帧不证明业务接受；普通输入收到结果才能显示内存接受，收到另一端视图才算该端观察到。断连未获完整匹配结果显示未知，不自动重发；data及最终upload须显式读回及CAS对账，event须以独立保留的同key核对。持久日志不扩大原连接、队列或逻辑存储预算，也不恢复普通内存事件或扩展投递。

完整文本通过原消息保护后，网络owner在原`try_send`入队前为input／data／event／upload四类调用的每个请求建立同一个一秒绝对请求期限，入队使用读取前预留的actor邮箱位置，满载背压沿上述规则；出队和worker启动不刷新期限。actor／Engine借用原连接close、会话绝对到期及shutdown观察停止，不新增逐任务cancel封套或后台任务API，详见[公开请求寿命与取消](events.md#公开请求寿命与取消)。原网络／会话owner仍发布关闭信号并释放连接，Engine和执行器各自结束候选、监督worker及回收资源；Host管理仍按actor实际执行命令的顺序生效。请求期限与会话寿命、客户端自身等待及actor管理请求三秒期限分别独立，不能以客户端超时推断服务端未提交。关闭／停机信号可在同步处理期间被原检查点观察，网络黑洞则不能保证远端即时获知；已准入COMMIT及真实清理错误遵守原终态，不用随后停止改写。

客户端请求号分配器只属于当前连接：创建新连接时先退役旧socket、输入及等待，再清空本地计数；取得当前主体的首个完整合法snapshot后，才从其requestFloor之后分配新用户操作的编号。同一连接内始终取本地已分配号与新floor的较大值，视图更新或unavailable恢复不能回退本地号。服务端Engine仍独占各主体已观察号上界，input、data、event及upload共用该floor，不能分别分配出重复号；data／event／upload本身不广播新snapshot，调用方仍须保留本连接已分配号。同主体floor耗尽时重登仍明确拒绝，另一主体不继承旧主体的耗尽。floor只表示已观察并消耗，不表示接受；未被服务端观察的旧连接局部号可以被新用户操作再次分配，但不自动重放旧输入或写操作，也不确认其结果。floor只保存在当前Engine内存；持久event去重另依赖精确包／主体／数据库作用域中的key及认证日志，不能把进程请求号当作持久幂等键或全局最新证明。

批准、启停和撤权只由受信 stdin 管理，默认拒绝；终端逐项显示包、能力、目标、用途、期限并确认。客户端不能修改授权。审批与管理共用有界 Unix 输入适配；后台 owner 退出唤醒主入口、保留真实错误并 join，具体输入/退出规则见 [事件契约](events.md)。测试可通过显式管理 stdin 重现相同操作，不能在 HTTP 添加测试授权后门。

验收含错误 CA/主机名、缺失/错误/过期凭据、错误 Origin/Host、伪造主体、超限、慢滴握手、慢端、断连、替换会话、退出与停机回收。浏览器标头拒绝与未知资源404的真实TLS回归必须保留会话及新合法操作恢复，不跳过证书验证。

验证代码按实际依赖分离：`net::rules_tests`独立检查HTTP/Cookie解析、内存会话与固定窗口规则，不创建socket；`net::tests`保留真实TCP/TLS/Socket旅程。非网络检查过滤后者时仍执行前者；net::connection::tests直接验证私有注销处理与内存会话，同样不创建socket，不能将其视为真实HTTP/TLS路由验收。内存会话测试使用显式单调时间和合成活动标志，确认错误登录不改变两主体原会话、替换/退出只发布相应关闭信号、绝对期限拒绝及重新登录恢复；subject_index到期判定自身不清除slot或回收lease，实际过期连接关闭和资源回收须由真实网络证据另行验证。此分离不改变生产契约或扩展平台资格。

受信 stdin metrics 的 `network` 只返回固定聚合，字段为 u64 饱和计数：`tcp_accepted`、`connection_limit_rejected`、`accept_rate_rejected`、`spawn_failed`、`connection_failed`、`tls_failed`、`http_rejected`、`login_rate_rejected`、`websocket_opened`、`message_rate_rejected`、`inbound_byte_rate_rejected`、`input_received`、`input_enqueued`、`input_backpressure`、`input_queue_full`、`input_queue_disconnected`、`connect_queue_full`、`connect_queue_disconnected`、`data_write_failed`；另有 `tls_handshake`、`data_write` 耗时，形状与分层边界见 [事件观测](events.md#分层成本与受保护负载)。TCP accepted 包含随后受保护规则拒绝的接入，owner 上限仍先于接入速率检查；拒绝在实际决策点计一次，拒绝响应写失败不抹掉该决定。HTTP rejected 包含所有 HTTP/WS 升级明确拒绝，login rate 是其中子集；TLS/I/O 错误与内部故障 503 不混作授权或保护拒绝。connection_failed 记录连接处理返回的全部错误终态，包括已有细分计数的拒绝、内部故障 503 和未单列的 I/O/协议失败；它不把错误写成成功，也不保存错误正文。正常关闭/退出，以及已正常写出并返回成功的 HTTP 拒绝响应，不增加该计数；HTTP 拒绝仍计 http_rejected。错误终态数值在连接资源释放后累计，owner panic 由网络线程返回错误暴露，不要求已失效的观测锁仍能记录计数。

input_received 在完整文本到达、消息速率检查之前累计；message_rate_rejected 覆盖文本与控制消息共用的固定窗口，不能在混合控制流量下用它推算文本数。input_enqueued 只计成功进入 actor 的 Input；Full/Disconnected 及 Connect 的入队失败分别记录，断连清理通知不混入业务输入失败。data_write 只计出站数据帧的实际 send 调用，data_write_failed 为失败子集；25ms 轮询超时后，仍按 250ms 绝对写期限判断是否到期。观测不授予权限，关闭、回收、认证和速率仍由对应owner执行；满队入站策略见下文。

## 入站容量预留与背压

共享入站预留、连接排队及取消的实测结果见[容量验证记录](../../development/m2/closeout.md#共享入站容量的局部重构)。

网络owner在推进下一次WebSocket读取之前，原子预留actor邮箱中的一个槽位；已排队值与所有未消费预留之和不超过原32槽，每个连接最多持有一个预留。它不携带请求正文、授权或执行权，不能增加计算并发、worker寿命或Store owner。正文完整后仍执行原消息／字节速率保护，再按原接收时点建立一秒绝对请求期限，并把预留转换为一次真实入队；不是未知请求的重新发送。解析错误、控制帧、WouldBlock、撤销、断连及正常退出释放未消费预留；接收者停止后仍返回原待发送值并释放预留。

容量不足时尚未接收新的完整业务请求，网络owner暂停推进读取，继续刷新已有出站结果，检查会话／关闭／停机，并共同等待原actor队列的容量及本连接出站就绪；腾槽、释放预约、出站消息或关闭均主动唤醒，原25ms有限周期仅作生命周期复核上限，不是固定睡眠。注册／撤销与资源边界见[事件契约](events.md#分层成本与受保护负载)前的背压定义。已有WebSocket部分帧仍受原16KiB限制，TLS及内核缓冲不被当作无限应用队列。背压不能保证内核I/O硬期限，也不会保活会话；容量不足可能延迟读取包括ping／close在内的后续帧，但服务端撤权与停机保持有界检查，不允许承诺暂停读时仍优先解析线上的控制帧。

Unix（除缺少MSG_DONTWAIT的AIX）TLS传输先以原绝对期限等待TCP／出站通知，再以每次调用的MSG_DONTWAIT读取TCP；就绪失效时返回WouldBlock，不再叠加第二次阻塞读超时，也不切换共享socket的O_NONBLOCK模式。无出站通知的握手／HTTP读取在相同绝对期限下重新等待，就绪失效不成为提前握手失败；WSS则交回原出站owner。每次实际读取前仍检查关闭／停机与原期限，rustls缓冲、认证及部分帧仍由原owner持有。非Unix及AIX保留原阻塞读取超时适配，此增量不赋予未测平台支持资格。

TLS底层写入由同一Socket owner的`tls/write`管理；握手、HTTP及WSS共用原会话／写入绝对期限。Linux等非Apple、非AIX的Unix以MSG_DONTWAIT／MSG_NOSIGNAL发送，只有实际背压才等待TCP可写；就绪失效、短poll超时及EINTR继续使用原期限。每次发送及等待返回后检查关闭／停机与期限，等待窗口最多25ms；不足1ms的poll余量向上取一毫秒，避免到期前忙等。Apple平台使用至多25ms的原生阻塞写超时，成功应用的选项仍由原owner缓存；本机回归未能以发送标志单独满足停止窗口，不能照搬Linux写适配。非Unix及AIX也保留短阻塞写适配，尚无本批运行资格。

写入尝试的WouldBlock／内核短超时只表示本次未接收字节，不提前终止仍在原期限内的写入；成功部分写出的长度原样返回，剩余后缀继续由rustls／Write持有，网络层不重发TLS记录或WS帧。原WSS出站及控制回复250ms绝对预算、父会话上限、错误终态和unknown语义保持；不刷新期限、不复制正文、不增加线程／FD／队列，不切换O_NONBLOCK。25ms是生命周期复核窗口，不是OS调度或系统调用的硬实时保证；实际平台及负载结果见[进度](../../development/progress.md)。

原直接try_send及失败计数保持：已经提供的值因满队失败仍计full；入站读前无消息的容量等待单独记为network.input_backpressure（等待循环数，不是请求数、拒绝数或丢失数）。不改写原压力验收中的input_queue_full、actor full或rate-limit条件；报告须同时展示真实背压及原计数。Connect／Disconnected生命周期命令继续原明确入队／关闭处理，不能从新预留推导其永不满队。实现与实际资格按[进度](../../development/progress.md)维护。

## 队列正文的所有权与清理

队列的可读与容量等待分别使用独立条件变量；入队只通知实际等待的读取owner，消费／释放预留只通知实际容量等待者，断开接收者同时通知两者。普通收件、只等待任务完成和容量等待分别按各自谓词在同一队列锁内登记及注销；完成通知须唤醒实际等待的普通收件或完成等待者，正文入队只唤醒普通收件者。早到的正文或完成标记保留在原谓词中，不能因省略空通知丢失容量释放、完成或停止。容量、原期限、顺序和计数不变。Unix出站通知允许合并：第一次尚未观察的入队在发布后写入一个非阻塞通知，后续入队复用该通知；网络owner在原队列锁下读取通知并重新允许发送通知，不能在读取与重新允许之间丢失并发入队。标记已设置但写调用尚未完成时，读取WouldBlock不清除标记，生产者随后完成原通知；通知允许晚于值被消费，但不承载或重复交付正文。通知不携带容量或授权，不等同于队列深度；每次返回原owner后仍按原有界批量排空队列，并保留EOF、满通知缓冲、接收者退出、发布后通知失败和新队列恢复。通知读端由连接独占，释放时停止对应队列接收并通知等待者，不新增FD或通知线程。实现与验证范围见[进度](../../development/progress.md)。

完整入站文本通过原消息保护后，网络owner复制给`Command::Input`的自有String立即由`Zeroizing`持有。该owner随原32槽邮箱转移，覆盖排队、actor待处理槽、处理完成、入队失败、旧连接拒绝及停机丢弃；解析只借用这份完整文本，不为清理另建正文副本。解析后的JSON值、Engine接受的状态及任务自有输入仍分别遵守所属生命周期，不能由原始文本清理推断其同时清除。

actor完成出站序列化后立即保护自有String，再转移给原容量8的连接队列；满队／通知失败、失效连接、接收端关闭、超额拒绝及停机丢弃均释放并清理这份自有正文。队列的值析构沿既有机制在队列锁和观测锁之外执行，不在锁内新增正文清理或I/O。出站预算和连接有效性复核通过后，网络owner将同一分配转移给tungstenite，不复制正文；此后的帧及TLS缓冲生命周期由协议库负责。

清理只覆盖这两个队列接管的自有完整文本，不覆盖入站原`Utf8Bytes`、Serde暂存与解析树、tungstenite／rustls／OS内部副本、已交付正文及强杀／abort。正常展开与显式关闭复用现有owner，不新增析构后台任务或跨owner回收。容量32／8、入站预留与背压、通知、顺序、计数、最终授权、原期限、认证加密及线程join规则保持；WSS公共封套与SDK不变。该保护不构成全链路无残留、堆取证或独立安全审计，实际验证及未闭合性能问题见[进度](../../development/progress.md)。
