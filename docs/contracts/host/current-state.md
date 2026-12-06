# 独立当前状态服务

状态为 Reviewed，范围限于协议与本地验证。受信部署管理和账号目录负责当前状态检查。本契约不授予 Host 能力。独立部署的验证范围见[进度](../../development/progress.md)。

## 部署与信任

当前状态服务与应用数据目录分别部署，独占一个加密记录及原私有目录lease；使用已有认证封套、私有文件事务及TLS1.3双向认证。管理员独立提供部署ID、记录钥、精确当前密文摘要、证书链、CA、CRL摘要和对端证书摘要。应用备份不包含该服务的记录、密钥或管理权。服务记录自己的整体回滚仍须由独立存储／系统账号／硬件或运维流程防止；同机器回环测试只证明协议和失败行为。

每个服务实例维护一份选定账号控制状态的当前摘要、控制修订、唯一激活实例及不回绕代次。账号控制摘要同时绑定原目录和原持久登录／额度账本；服务不保存账号密码、邮箱、设备、Host授权或业务数据，不成为第二份账号目录。目录每次重开产生新实例，管理员显式激活该实例后才能绑定当前状态客户端；旧实例即使保留完整旧目录及原钥也不能通过新鲜检查。应用客户端只执行当前检查及原owner事务的准备／完成操作，不取得激活或撤销管理权，也不从回复学习期待的目录、实例或摘要。

账号控制修订为目录修订与尝试账本序号的有界和，溢出拒绝。控制摘要为SHA-256，固定域`Ekdys account current snapshot\0\x01`后依次编码部署32B、目录修订u64大端、目录密文摘要32B、账本序号u64大端、账本密文摘要32B。目录变更、持久尝试预留或额度政策发布分别沿唯一原writer使控制修订严格加一；两份文件都必须匹配独立当前选择。启动信息分别交付原`recordHash`／`revision`和控制`currentHash`／`currentRevision`，后者用于当前服务激活，不能将目录摘要单独当作整份控制状态。仅还原旧账本不再能通过当前检查；邮件配置及预算使用下述独立绑定；管理员及其他控制owner使用下述精确控制文件范围。

## 当前检查与提交

专用用途为`dev.ekdys.current-state`；同一可信配置核对独立精确对端、名称、完整链和CRL。每次请求含随机nonce和完整期待值，回复精确绑定请求，固定长度，未知操作、非规范长度及尾随内容拒绝。使用原15秒网络上限，并收紧到调用者剩余期限；服务复用有界准入，最多4个待认证连接，普通命令最多64次接入、显式deployment模式最多4096次，每个连接最多3秒；不缓存允许、不重试、不换路。当前检查同时比较部署、激活实例、控制修订和摘要。断线、撤销、超时、状态不匹配或服务不可用均拒绝受影响操作。

账号目录绑定后，原开始、提交和交付复核同时查询该服务。跨两个owner不伪造原子性：先持久登记唯一候选（阻断其他读取），再沿对应的原目录或预算事务发布，最后确认服务当前值。候选包含旧选择、新摘要及严格递增控制修订；只有同实例同候选可在准备期间复核或完成。成功返回前两者均须确认。任何未知结果保留候选并退役当前目录实例，不能自动取消、覆盖、重放或回到旧选择。

## 邮件配置与预算绑定

邮件运行时使用独立于账号目录的当前状态记录及激活实例，复用同一当前检查／准备／完成协议。配置与预算的组合摘要使用域`Ekdys mail current snapshot\0\x01`，依次绑定部署32B、配置修订u64大端、配置密文摘要32B、预算序号u64大端和预算密文摘要32B；控制修订为配置修订与预算序号的有界和。发送和验证码验证都必须先持久预留，只有原预算writer和独立服务确认完成后才继续；未知预留不退款、不重试，运行时退役。最终邮件交付检查失败保留原SMTP结果未知语义。

受信装配通过`ConfiguredMailer`打开精确配置、取得待激活的公开组合选择并绑定独立客户端，然后消费为原`VerificationMailer`。配置替换、预算单独回滚、旧运行实例、独立服务不可用均拒绝。离线邮件配置／恢复仍需要原管理员及独立当前摘要；不能自动重新激活邮件实例。实际命令接入与验收状态见进度。

## 管理与恢复

### 管理员绑定

管理员运行owner在读取精确选择的加密记录后产生新实例，独立状态选择绑定部署、该实例、凭据修订和记录密文摘要。部署监督方显式激活后，账号owner才接受远程管理员认证。登录沿原管理员KDF；当前检查、身份交付、管理动作和重新认证都复用原AdministratorSession，并在开始及敏感交付／提交时检查同一独立绑定。普通账号、设备或插件票据不能构造管理员会话。

凭据和恢复权威轮换把原绑定移动给唯一AdministratorChange，精确确认及适用签名核对后，沿同一准备／发布／完成协议推进独立状态。变化后旧会话不能恢复；未知结果保留两方候选并关闭当前owner。离线恢复必须显式绑定所选原状态与新实例，不能以本地文件通过认证替代全局当前检查。具体入口及验证状态按进度登记。

初始化只能创建新记录；打开必须匹配管理员独立提供的精确密文摘要。激活／撤销／恢复只通过本机受信管理入口，网络检查身份不取得这些权限。激活和撤销递增服务代次，耗尽拒绝。待决候选只允许管理员显式核对目录实际持久状态后选择旧值或候选值，再激活新实例；无法确认时继续关闭。重新激活不恢复Host grant或旧账号会话。旧密文、错误钥、替换／损坏文件、错误权限和重复owner均拒绝并保留原文件。

服务正常路径显式关闭lease；输出失败不能回滚已提交记录。秘密输入走匿名通道，固定错误码不输出证书私钥、记录钥、账号或业务正文。正式部署的独立状态保管、双机故障、备份与全局回滚资格单独验收。

## 部署命令与密钥输入

Unix构建的`ekdys-server current --help`列出以下入口。`FILE`所在目录必须已有、属于运行账号且为0700；记录为0600。`DEPLOYMENT`、`INSTANCE`、`CURRENT_HASH`和`STATE_HASH`为独立提供的64位小写十六进制值，`REVISION`与`GENERATION`为规范十进制整数。命令参数只含公开选择，根钥通过匿名stdin管道传入，不能放入shell参数、环境变量或文件示例。

```text
ekdys-server current init FILE DEPLOYMENT INSTANCE REVISION CURRENT_HASH
ekdys-server current inspect FILE DEPLOYMENT STATE_HASH
ekdys-server current activate FILE DEPLOYMENT STATE_HASH GENERATION INSTANCE REVISION CURRENT_HASH
ekdys-server current revoke FILE DEPLOYMENT STATE_HASH GENERATION
ekdys-server current serve FILE DEPLOYMENT STATE_HASH ADDRESS ROOTS CHAIN CRLS CRL_HASH CLIENT_PIN REQUESTS
ekdys-server current supervise FILE DEPLOYMENT STATE_HASH ADDRESS ROOTS CHAIN CRLS CRL_HASH CLIENT_PIN REQUESTS SECONDS
ekdys-server current deployment FILE DEPLOYMENT STATE_HASH ADDRESS ROOTS CHAIN CRLS CRL_HASH CLIENT_PIN REQUESTS SECONDS
```

前四个命令stdin只接收32字节记录钥并要求EOF；`serve`／`supervise`／`deployment`追加不超过共享TLS预算的PEM私钥。Linux 在读取前核验输入是内核 `pipefs` 中的 FIFO。秘密读取最长15秒，并受原入口剩余期限约束。缺少EOF、超限、普通文件或终端输入明确拒绝。部署者使用已有秘密保管进程建立匿名管道，禁止将钥复制进命令示例或日志。证书链、CA及CRL文件只含公开材料，均有长度与文件类型检查。

`serve`绑定显式IPv4地址，`REQUESTS`为1至64；认证服务寿命不超过原15秒及父期限，不在循环中刷新。共享准入owner最多接受64次连接并同时保留4个待认证连接，每个连接最长3秒。只有业务回调之前的无效连接可被拒绝后继续接入；已经派发的操作失败立即返回，禁止自动重放。服务输出监听地址及公开状态收据，不是自动重启守护进程。离线管理必须先释放该记录lease；管理操作与服务不能同时持有同一记录。服务退出、网络错误或未知状态不得自动重新激活，也不能从磁盘自行学习当前期待摘要。

`supervise`用于有人工等待的账号流程，`SECONDS`必须为1至900，仍限制1至64个请求及64次接入。服务父期限固定，空闲等待不消耗尚未接入的单请求预算；每次接入后最多15秒，TLS仍最多3秒。期限、接入额度或错误到达后退出并释放原owner，不循环重新激活或从文件学习最新状态。`deployment`明确选择1至4096个请求及接入，用于每次敏感操作都需多次当前复核的控制文件部署；父期限仍为1至900秒、单请求15秒、TLS3秒、待认证并发4，不能循环刷新。跨进程管理及本地恢复使用下述保护入口。超过寿命或预算后需受信部署方明确选择下一次服务，不能自行信任磁盘或重启激活。

每次管理成功及网络处理后返回JSON收据，包含`stateHash`、`generation`、`active`、`instance`、`revision`、`currentHash`和待决候选的公开选择。部署管理方独立保管新收据，之后打开使用对应`STATE_HASH`。公开收据写出复用有界deadline writer，最长15秒并受父期限约束，恢复描述符原可设标志；监督方须持续读取收据。服务未能交付收据但可能已发布时，保留密文和候选，按独立管理对账处理；不把旧摘要失败解释为允许覆盖文件。

## 实现及验证边界

协议由`crates/ekdys-peer/src/current.rs`维护，状态owner在`apps/ekdys-server/src/current.rs`，命令入口在`apps/ekdys-server/src/app/current.rs`；原`UserDirectory::bind_current_authority`将目录的开始、提交和交付检查接入同一客户端。绑定依赖管理员先选定`authority_instance()`与账号控制修订／摘要；已经绑定的owner遇到服务错误会退役，不回退到本地判断。

远端账号及管理员命令在监听前强制独立绑定；账号目录和邮件预算使用各自组合状态。其他控制owner通过下述保护入口接入。未加保护前缀的原本地命令保留独立静态摘要模型，不能当作已接入在线全局当前状态。当前服务不撤回已经交付的明文；其自身的整份回滚仍由独立保管部署防止。

### 精确控制文件范围

受信部署者在`ekdys-server`或`ekdys-key-provider`的原命令之前使用：

```text
--current-files DEPLOYMENT REVISION MANIFEST_HASH SECONDS ORIGINAL_MODE ...
```

公开参数使用同一64位小写十六进制选择；修订从1开始、运行变化递增，父寿命1至900秒。stdin和stdout必须是验证过的同UID匿名AF_UNIX stream socketpair端点，允许分开的输入／输出端点。首先输入u32大端长度和以下严格JSON清单，最多1MiB、512个文件；此上限容纳原256段授权历史及其控制文件，不减少原历史上限：

```json
{"version":1,"files":[{"path":"/absolute/private/config","role":"configuration","hash":"independently-selected-64-lowercase-hex"}]}
```

路径必须使用真实规范父目录，不能重复；选定角色必须与原owner一致。角色为accounts、user-directory、user-attempts、mail-configuration、mail-budget、configuration、checkpoint、authorization-state、authorization-archive、media-archive、startup-credentials、provider-record，以及对应构建支持的system-credentials和storage-reference。hash是原始文件字节的SHA-256；仅明确选定的创建目标可为null。缺失的父目录由部署方事先准备。排序后按version／files及path／role／hash的字段顺序序列化，组合摘要为SHA-256（`Ekdys deployment control files\0\x01`＋规范清单）。从待验文件临时计算新期待不能替代独立选择。

入口返回`activation-required`、owner=control-files、本次随机instance及精确revision／currentHash。监督方核对自己的期待值后，在独立状态服务显式激活，再输入下述同一当前客户端材料；之后才执行原命令的私密输入协议。完成时stdout返回state=current-files、instance、revision、hash和更新后的manifest。该收据用于对账，不能自动成为下一次启动的可信选择；受信部署方核对已批准候选并独立保存后，明确选择新计划。

控制范围只持有原文件的路径、角色和摘要；各域继续负责解密／签名／授权，private_file仍是唯一私有文件writer。每次创建／替换／移除先独立prepare，再执行原同步和原子发布，最后complete；每次文件变更严格增加组合修订。多文件发布保持原检查点恢复事务，不伪造跨文件原子性。待决期间其他线程拒绝读取；原线程仅可检查自己精确候选。读取／权限失败、内容替换、独立检查失效及结果未知使本次范围退役；恢复文件不能复活它。未知候选和密文保留，显式核对后另行激活。

保护入口覆盖原管理员初始化／轮换／签名恢复、本地用户与邮件管理、配置／包发布及恢复、持久授权／历史、启动凭据、供钥记录和对应系统密文的原读取／发布路径。账号秘密和供钥响应写出前复核当前状态。实际服务将同一范围交给原actor／network，HTTP、WebSocket交付、请求提交和扩展完成沿原期限再次复核；不新建权限表或缓存允许。远程管理监督器强制每个服务／发布计划带此前缀，每个替代进程重新显式激活。

### 远端账号启动的绑定协议

远端账号命令 `--serve-user`、`--serve-device`、`--serve-user-devices`、`--serve-user-password` 和 `--serve-user-email` 共用绑定协议。本地管理员和恢复命令使用保护前缀时受相同的控制文件保护。该接线的实现与测试状态以进度为准。

匿名同UID监督通道交付目录根32B后，服务端先返回`state: activation-required`及本次`instance`、`revision`、`recordHash`、`currentRevision`、`currentHash`；此时不开放账号监听。受信监督方核对独立期待的目录及预算控制选择后，在独立状态owner显式选定该新实例；不能由账号服务自动激活、从磁盘或网络回复学习最新摘要。监督方再传入当前服务IPv4 4B＋port2B＋对端叶摘要32B、主机名字节数u16大端及1至253字节UTF-8主机名，随后按原共享格式交付四个u32长度、roots／crls／chain／key和独立CRL摘要32B。此材料只用于固定`dev.ekdys.current-state`用途。

账号服务完成新鲜绑定后才读取原账号监听／TLS材料并返回地址。邮箱入口还会读取邮件根32B，返回owner=mail、instance、recordHash、currentRevision、currentHash，要求监督方独立激活邮件配置／预算实例并通过相同格式绑定第二个当前服务；两份绑定均完成前不开放邮箱监听。未激活、选错实例／摘要、服务不可达或监督通道关闭均终止启动；没有跳过当前服务的远端模式。原15秒启动父期限保持，材料读取与绑定检查不刷新。之后登录、身份交付、设备和密码变更继续消费同一绑定，原prepare／publish／complete及unknown语义保持；本地管理／恢复及其他控制文件使用上述保护入口；独立部署和长期运行资格分别验收。

本地验证覆盖真实TLS请求、目录事务、待决恢复、旧实例拒绝、文件替换／权限／错误钥、代次耗尽和实际CLI管理。独立机器、独立备份域、系统保管及长期监督未验证；环境约束和本轮测试结果见[进度](../../development/progress.md)。
