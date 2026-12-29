# 客户端服务器配置

<img src="../../apps/ekdys-server/assets/logo.svg" alt="Ekdys Server" width="64" height="64">

客户端导入的**服务器配置**提供连接地址和 TLS 信任信息；部署者使用的**服务端启动配置**指定服务进程的监听、证书和插件路径。账号密码在登录时单独输入。

`ekdys-cli` 管理一个默认服务器，以及按插件实例设置的覆盖值。未覆盖或选择default的实例跟随当前默认服务器；指定服务器的实例保持独立，local明确表示本地模式。P2P配对、插件安装来源、账号登录及运行权限分别管理。完整边界见[连接契约](../contracts/host/server-connections.md)，实际验证见[进度](history/server.md#服务器完整配置替换)。

在 macOS 活动监视器中，管理监督器启动子服务后，两者分别显示为 `ekdys-server(manager)` 和 `ekdys-server(service)`。子服务退出并回收后，监督器恢复 `ekdys-server`。Linux 使用符合内核长度上限的 `ekdys-server(m)` 和 `ekdys-server(s)`。GUI 内置的 CLI 沿用系统沙箱。在仓库根目录运行 `python3 -m scripts.checks.process_roles` 可按 PID 和父 PID 查看本用户进程。同类进程重名时追加 PID，在活动监视器中可用该 PID 定位。

## 标准服务端启动配置

标准服务可把原 `--serve` 的固定选择保存为文件一次复用。命令使用独立保存的配置文件 SHA‑256。

```sh
ekdys-server --serve-config startup.json EXPECTED_SHA256
```

```json
{
  "certificate": "tls/server.pem",
  "privateKeyFile": "tls/server.key",
  "configuration": "credentials.json",
  "checkpoint": "checkpoint/current.json",
  "bootstrapPublicKey": "独立核对的引导公钥",
  "configurationSha256": "独立核对的配置摘要",
  "worker": "bin/ekdys-worker",
  "application": "plugins/example/dist/server"
}
```

这个文件只放路径与公开校验值。`application` 填实际选定的服务端插件包目录。省略 `bindAddress` 时，服务端通过本地 IPv4 路由选择取得默认出站接口的源地址，并仅接受 RFC 1918 私网地址后绑定该单一地址；路由查询不会发送 UDP 数据。无可用私网路由时启动失败，不回退到通配或回环监听。管理员可在受信启动配置中显式指定单个 RFC 1918 私网 IPv4 地址来选择其他接口，也可显式使用 `127.0.0.1` 仅供本机访问。服务不会监听 `0.0.0.0`。私网监听要求 TLS 叶证书包含该 IP SAN，并使用该 IP 与端口验证 HTTP Host。系统从文件所在目录解析相对路径。可选的 `extension` 指定扩展包，SQLCipher 构建可加 `"storage":{"reference":"reference/storage.json","sha256":"…" }`。文件须为私有普通文件，先核对完整字节的独立 SHA‑256，再解析封闭字段。服务仍执行原管理员证明、插件准入、权限同意与密钥输入。涉及持久授权、独立当前状态或受保护供钥的启动使用下文的原入口。

各插件的部署示例见[插件目录](../../plugins/README.md)。

### 并发、速率和队列

在受信启动配置中按需加入下面的字段。示例适用于同一来源需要多条连接的私网部署，具体数值需结合可用内存、CPU 和实测负载选择。修改后需重新独立核对启动文件的 SHA‑256。

```json
{
  "networkPolicy": {"allow": ["192.168.10.0/24"], "deny": [], "maxConnections": 128, "maxPerIp": 32},
  "runtimeLimits": {
    "workers": 64,
    "acceptsPerSecond": 32,
    "loginsPerSecond": 16,
    "messagesPerSecond": 64,
    "inboundBytesPerSecond": 524288,
    "actorQueue": 128,
    "selectionWorkers": 4,
    "outboundQueue": 16
  }
}
```

- `networkPolicy` 负责[来源和连接总量](../contracts/host/accounts.md#网络准入与在线用户详情)。独立服务省略时总量与单 IP 默认均为 8。选择无限总量仍执行单 IP 限额和运行预算。
- 账号插件服务在启动时读取管理员界面的运行设置。独立服务从启动文件的 `runtimeLimits` 读取同名字段。留空或省略表示自动分配，重启对应服务后生效。各数值为正的 32 位无符号整数，出站队列至少为 2，以便一次预留两个交付位置。未知字段、空值、浮点数及越界值均拒绝启动。队列和执行线程按实际需求增长。
- Unix SQLCipher 的 `selectionWorkers` 默认取系统可用并行度，读取失败时采用单线程。实际在途上限取该值与签名配置主体数的较小值。仅在需要纯计算时创建线程，同一主体的请求按序执行。
- 每个监听的 `workers` 默认为可用并行度乘 8，无法取得时按一个逻辑处理器计算。它限制阻塞 I/O 的并发工作数。每秒接入和 HTTP 登录默认分别为 8 和 8。每条 WebSocket 每秒默认允许 32 条消息、262144 字节。业务输入队列默认 32，单连接出站队列默认 8。
- 账号插件监听可在动作名之后、其他可选参数之前传 `--connection-limits WORKERS ACCEPTS_PER_SECOND`。共享注册目录的登录监听可在 `--login` 之后、`--publish-services` 之前传相同参数。两个数均为无前导零的正十进制整数，仅覆盖对应账号登录监听的管理员设置。注册流程、密码验证和授权预算独立执行。
- 网络准入、线程、速率和队列限制分别生效。线程已满时关闭新连接。每秒窗口按单调时间重置，连接退出归还并发额度。加大这些数值不会改变协议字段、单帧大小、认证期限或应用可用的身份数。


## 独立应用进程的账号插件监听

服务端支持通过以下入口装配账号插件。仅使用临时记录的应用可选择默认构建，持久记录需要 SQLCipher 构建及对应的存储装配。应用沿用受保护启动和权限同意，账号目录单独绑定其已有当前权威。两个入口必须选择同一部署标识。`APP` 选择部署的应用包。客户端包摘要由部署方独立核对，`ACTION` 使用应用的公开动作。

```text
ekdys-server --plugin-account USERS DEPLOYMENT USER_HASH CLIENT_PACKAGE_SHA256 ACTION [--connection-limits WORKERS ACCEPTS_PER_SECOND] [--announcements ABSOLUTE_FILE] [--additional-source IPV4] \
  [--registration MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM APPROVAL_FILE] \
  --current-files DEPLOYMENT REVISION MANIFEST_HASH SECONDS \
  --serve [STORAGE_OPTIONS] CERT KEY CONFIG CHECKPOINT ROOT CONFIG_HASH WORKER APP [EXT]
```

监督方在原匿名同 UID 双向通道内先交付账号目录根。从已验证的匿名输出通道收到账号 `activation-required` 后独立激活该目录，再交付原当前客户端材料。若选择同部署的公告文件，此时输入独立的 32 字节公告根，普通账号可经原账号协议读取适用于本人的公告。随后写入插件会话准入帧、账号监听 IPv4（4 字节回环或内网地址）和端口（`u16be`，0 由系统分配），以及原仅密码监听使用的来源 IPv4 和 TLS 证书／私钥两段长度帧。准入帧必须包含选定的客户端包。仅在私网绑定且使用独立账号目录时，可加 `--additional-source IPV4` 让另一台指定的私网设备连接原账号监听。两台设备继续使用同一个监听、账号授权、TLS 与请求预算。原来源和附加来源须不同。若启用注册，接着交付下面的注册材料。之后按原协议提交应用控制文件清单、独立激活及启动材料。应用控制文件清单只选择属于应用控制域的文件。账号目录和登录额度沿各自权威复核。

`account-plugins-ready` 给出登录地址和账号目录实例。普通账号经 `server connect-public-account` 或受信 CLI 的 `server connect-account` 登录，再通过加密本地通道打开获准插件会话。未启用注册的部署仍由签名启动配置选定应用主体。启用注册的部署允许该目录内的有效普通账号参与选定的应用入口，应用准入和存储权限继续由原宿主核验。账号监听按[网络准入策略](../contracts/host/accounts.md#网络准入与在线用户详情)并行处理长连接和探测，寿命受外层启动期限约束，上限 900 秒。[账号会话契约](../contracts/host/accounts.md#同一账号连接中的插件会话)


启用 `--registration` 时，四个参数依次选择邮件密文文件、独立核对的邮件摘要、SMTP 信任根 PEM 和注册审批密文文件。服务端发出 `registration-approval-key-required` 后，接收审批根和邮件根，各 32 字节。随后发出 `activation-required`，其中 `owner` 为 `mail`。监督方独立激活邮件当前状态，再提交当前客户端材料及注册端口 `u16be`（0 由系统分配）。注册使用登录监听的 IPv4、来源限制和证书，并在就绪回执中额外提供 `registrationAddress`。按[共用目录的配置方式](#注册和登录共用目录)填写公开配置中的登录和注册端口。注册最多处理 256 个流程、接收 4096 次连接，并受同一个外层期限约束。

受信管理启动计划选择该模式时，部署监督器收到相同的两条提示。第一条以一个长度帧返回 64 字节根，第二条以一个长度帧返回邮件当前客户端材料及两字节端口。管理员管理监听应选择同一部署的审批文件。正常执行 `quit`、停止或重启时，`account-directory` 回执先于 `current-files`，包含 `instance`、`recordHash` 和 `revision`。回执供本机部署监督器保存。管理进程在继续使用同一启动计划时采用已核对的账号目录摘要。显式选择新发布计划时，由部署方核对其账号目录选择。进程异常退出或回执遗失时，沿独立当前权威的恢复流程核对账号目录。

注册与账号插件会话复用同一个普通账号目录。在 `--plugin-account` 中启用 `--registration`，取 `account-plugins-ready` 的账号地址及实例作为共享 `account` 条目。CLI 从该账号监听取得注册端口，已登录的账号通过同一连接打开受信部署允许的插件会话。由密码管理监听监督的子进程可在 `--registration` 之前加 `--publish-services`，监督器在邮箱启动材料之后交付管理坐标。直接启动该模式时，监督调用方交付一个 `u32be` 长度及最多 1024 字节的坐标 JSON，只有可选 `administrator`（`authority` 和 `port`）。管理与账号地址须使用同一绑定 IPv4、TLS 身份及部署，管理坐标仅向同主机来源发布。真实邮件须为该部署接入已授权的发信服务。

## 首次建立配置

使用本人未录制、未共享的前台系统终端；不要在代理工具、CI、聊天或记录输出的终端中输入真实根。准备本人拥有、模式0700的私有目录，记录路径必须绝对且尚不存在。程序不会递归建目录、接管旧文件或创建明文密钥文件。

```text
ekdys-cli server terminal init ABSOLUTE_RECORD
```

1. 输入PRIVATE、CREATE，确认私密终端及新记录。
2. 程序生成独立随机配置根和profile，只向控制终端显示。将两者分别保存到独立密码管理器，再输入SAVED；不要把根与密文记录放在同一可复制目录。
3. 检查空配置候选，将sha256保存到密码管理器，再准确回输该摘要才提交。记录为0600认证密文，失败不自动覆盖或重新初始化。

所有输入均不回显，每次只回答当前提示；提前排队输入会被丢弃。根和元数据仍可能存在本人终端的滚动历史，完成后按终端设置清理。整个交互上限900秒；正常／错误返回显式恢复终端，外部强制终止不能保证恢复，必要时在本人终端运行stty sane。

## 添加服务器与设置默认值

```text
ekdys-cli server terminal change ABSOLUTE_RECORD PROFILE CURRENT_SHA256
```

输入独立保管的配置根，选择操作。每次变更先核对候选元数据，独立保存新摘要并回输确认。下次操作使用已保存的摘要。

| 操作 | 输入与效果 |
| --- | --- |
| `add` | 填写本地服务器 ID、HTTPS 源、IPv4、独立核对的叶证书和 CRL 的 SHA-256，以及公开 CA 和 CRL 的 PEM 文件路径。HTTPS 源只含名称与可选端口，每份 PEM 最多 32 KiB。 |
| `default` | 输入已有 ID 设为默认，直接回车清除默认值。 |
| `remove` | 删除已有 ID。先解除使用该 ID 的默认值和插件绑定。 |

## 更换地址、证书或CRL

在 `change` 中选择 `replace` 和已有 ID，重新提供 `add` 的全部连接与信任材料。发布前核对候选地址、叶证书、CA、CRL 和新配置的摘要。替换保留默认值和插件引用，达到八台上限时也可执行。

沿用本地 ID 不会转移远端身份或权限。需同时保留两个目标时，用 `add` 建立第二个 ID。取消或确认失败保留原记录；发布后返回 `unknown` 时，用保存的原摘要和候选摘要重新打开核对。

## 插件覆盖与恢复跟随默认

在 `change` 中选择 `bind`，输入已准入的包目录、插件实例和目标。目标可以是服务器 ID、`default` 或 `local`。绑定包含包 ID 和摘要，更新包后须重新核对。选择 `unbind` 并输入实例即可恢复跟随默认值。

配置变更只影响新操作，在途旧配置的结果拒绝交付。连接失败直接报错，不切换目标或重放。 [服务器连接契约](../contracts/host/server-connections.md)

## 查看及连接检查

```text
ekdys-cli server terminal show ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server terminal probe ABSOLUTE_RECORD PROFILE CURRENT_SHA256
```

`show` 在私密控制终端显示转义后的元数据。`probe` 根据包和实例的绑定，通过 TLS 1.3 请求 `GET /health`，验证证书链、名称、固定叶证书、整链 CRL 及正常连接结束。网络阶段最多 15 秒，且受交互剩余期限约束。

`transport=ready` 表示健康端点可达，账号身份在登录时单独核验。配置根、profile、预期摘要或密文记录无效时拒绝操作。 [图形登录](#图形登录) · [持续普通账号连接](../contracts/host/accounts.md#持续普通账号连接)

## 受限远端设备会话

以下设备登录、密码登录、本人设备管理与密码轮换四个服务端命令都要求[独立当前状态绑定](../contracts/host/current-state.md#远端账号启动的绑定协议)。监督方交付目录根后，先核对`activation-required`中的新实例与独立目录期待并明确激活，再提供当前服务的认证配置；确认成功后服务端才接收账号监听材料并返回地址。当前状态不可用或被撤销会拒绝受影响操作，不转用客户端缓存或本地目录判断。此入口仍是有界参考服务，长期部署及全部控制账本资格分别验收。

已登记设备的结构化入口为`ekdys-cli server login RECORD PROFILE CURRENT_SHA256`。它使用相同宿主默认／插件覆盖和完整配置复核，在独立mTLS准入、设备签名及原账号目录认证后，只允许身份查询和退出。全程只有一条原15秒连接，没有长期bearer、自动重连、备用服务器或P2P换路。服务端装配为`ekdys-server --serve-device FILE DEPLOYMENT EXPECTED_HASH USER_ID GENERATION DEVICE_PUBLIC_KEY`，一次显式准入一个设备。

两端由受信本地控制方通过原匿名同UID通道提供材料；CLI请求和结果另外认证加密，设备私钥保留在独立本地签名方。精确输入、序号、用途／连接绑定及拒绝语义统一见[账号契约](../contracts/host/accounts.md#受限远端设备会话)，不将秘密放入命令行或明文配置。该结构化接口供受信客户端运行时消费；私密人工终端入口见下节，复用同一Registry与网络协议；邮箱注册／恢复入口见下节；远程管理员使用下述管理入口，GUI与业务消费者分别待验。

## 受限远端普通密码会话

结构化入口为`ekdys-cli server login-password RECORD PROFILE CURRENT_SHA256`；服务端为`ekdys-server --serve-user FILE DEPLOYMENT EXPECTED_HASH USER_ID`。仍由受信本地控制方提供匿名同UID通道，沿密文配置的默认服务器、AEAD 本地请求及独立 mTLS 准入。请求 operation=password，提供独立 authority／deployment／user、password 和客户端 chain／key；password是激活或本人轮换后一次交付的64字符随机凭据，不来自插件、命令行、环境或普通文件。

客户端完整核对指定账号、当前运行实例与同连接TLS绑定挑战，并复核配置后才交付密码。成功只允许连续序号的whoami／logout，返回固定user身份及authentication=password，不返回密码或伪造设备代次；沿原15秒总连接预算，不自动重连或换路。密码只向独立认证的选定server披露，该协议不是PAKE。完整字节、预算、拒绝和剩余准入见[密码会话契约](../contracts/host/accounts.md#受限远端普通密码会话)。

常驻部署的通用服务端由 `--serve-config` 及受信监督输入控制。桌面托盘保留应用时，本地 `ekdys-cli gui` 空闲阻塞在输入管道。账号长连接由客户端的 `server connect-public-account` 或受信 CLI 的 `server connect-account` 接入。部署方可以选择固定账号的 `--serve-user-session`、[共用注册目录的登录监听](#注册和登录共用目录)或[独立应用进程的账号插件监听](#独立应用进程的账号插件监听)。关闭监督通道触发服务端收尾。应用退出关闭本地连接，显式退出账号还请求撤销对应恢复凭据。

此入口补齐受限账号密码链路；邮箱流程另见下节；多客户端邮箱部署准入见下节，独立保管及业务消费者按进度核对；管理使用下述入口。纯P2P仍使用独立配对，无需服务器账号登录。

## 受限远端本人设备管理

结构化入口为`ekdys-cli server devices RECORD PROFILE CURRENT_SHA256`，服务端为`ekdys-server --serve-user-devices FILE DEPLOYMENT EXPECTED_HASH USER_ID`。原受信控制方使用同UID匿名通道、加密请求和独立mTLS；原普通密码会话只管理本人设备，不指定另一账号、角色或Host权限。人工入口使用下节同一账号前端，不复制设备目录。

初始请求operation=register-device或revoke-device，共同输入package／instance、独立authority／deployment／user、password和chain／key；登记额外输入device_public_key，撤销额外输入device_generation（非零十进制字符串）。登记收到tag1的device-proof消息后，由独立本地签名方核对完整账号／公钥／新代次及连接用途，再通过加密operation=device-proof、signature返回证明；私钥不进入CLI。受信CLI已先完整核对服务端挑战的独立选择及TLS exporter。

收到tag1的prepared候选后，受信控制方保存recordHash、revision、deviceGeneration及操作目标；只有明确同意才加密回复operation=confirm、record_hash。拒绝／取消就关闭该通道。服务端监督通道同样先交付prepared候选，再在提交后交付committed；监督器应在受控保管方保存摘要，写入到socket本身不证明已经独立持久保存。正常客户端tag2收据精确回显候选，随后退出；每条原15秒连接只有一次变更。

确认开始发送后的任何错误可能是已提交但结果丢失，按unknown保留原／候选，不自动重放；服务端操作者使用事先保存的摘要显式重开目录对账。设备撤销使旧会话失效，同公钥重新登记分配新代次；成功后可用原server login设备入口验证。完整字节、用途和故障边界见[账号契约](../contracts/host/accounts.md#受限远端本人设备管理)。纯P2P配对仍独立，不增加服务器登录依赖。

## 受限远端本人密码轮换

结构化入口为`ekdys-cli server rotate-password RECORD PROFILE CURRENT_SHA256`，服务端为`ekdys-server --serve-user-password FILE DEPLOYMENT EXPECTED_HASH USER_ID`。受信本地控制方经原同UID匿名通道提供根，AEAD请求operation=rotate-password及package／instance、独立authority／deployment／user、原password、chain／key；密码、配置及结果不进入argv、环境或stdout。用途独立于登录、设备管理及P2P，不接收新密码、其他账号或管理权限。人工入口使用下节同一账号前端与消费式秘密交付。

原普通密码认证后，同次原密码再次通过本人轮换gate；保留固定KDF及原尝试预算。客户端tag1和服务端监督器均先收到prepared的recordHash／revision／revokesAllDevices=true，控制方独立保存候选，只在明确同意时加密回复operation=confirm及准确record_hash。确认前取消不变更密码；整个连接共用原15秒期限，无自动重连或换路。

成功tag2以认证密文一次交付新password、本人id、固定user角色和精确候选；立即将新凭据及摘要保存到独立受控保管方。原密码、全部旧设备会话／挑战不再有效，同公钥可用新密码显式登记为更新代次。服务端监督器的committed只含公开元数据，不含密码。

确认开始发送后发生任何错误均可能已提交，保留原／候选并显式核对，不能自动重试、回滚或重发。完全丢失新密码时，此接口无法取回，可由[管理员在场的邮箱恢复](local-mail.md#普通账号丢失密码后的邮箱恢复)验证原邮箱并生成新凭据，也可使用下述认证客户端的邮箱自助找回；能核对目录是否已变更不等于能恢复丢失凭据。完整边界见[账号契约](../contracts/host/accounts.md#受限远端本人密码轮换)。本功能不增加纯P2P的服务器登录依赖。

## 本人账号的受限远端预览

结构化入口为`ekdys-cli server preview-media RECORD PROFILE CURRENT_SHA256`，供受信本地控制方通过原匿名同UID加密通道使用，尚无人工TTY前端。服务端须由可信装配显式启用media构建，选择同一账号目录、本人Store、Host及独立已核对的Linux媒体后端；默认构建和安装行为不变。

密文请求为account和preview两个严格对象。account包含package、instance、authority、deployment、user、password、chain、key；preview使用kind=record和record／revision／profile选择精确记录，或kind=plugin和request选择原data封套文本。账号及TLS材料复用原密码认证选择。完整结果经本地tag2认证密文交付，失败返回结构化错误及非零退出码；不在stdout输出像素或秘密，不保存明文文件，不自动重试或切换记录。字段、格式、预算及拒绝语义统一见[媒体契约](../contracts/host/media.md#本人账号的受限远端预览)。本人路由只允许本人命名空间；部署选择的共享对象路由沿同一协议复核精确授权，见[共享预览](../contracts/host/media.md#共享媒体对象的受限远端预览)。[插件选择器与原Engine受信Rust入口](../contracts/host/media.md#插件选择与原engine预览)通过`UserDirectory::serve_plugin_media_preview`及`PluginMediaAccess`接入独立认证用途，必须绑定独立当前权威且Store命名空间等于已认证用户；客户端复用上述命令，传输与结果格式见[插件交付](../contracts/host/media.md#插件预览的认证交付)。客户端[内置附件播放](../contracts/host/media.md#界面呈现与服务端预览)独立于本预览入口。远端预览组件在其他系统上的隔离仍待验收。

## 图形登录

macOS 和 Android 使用同一个服务器设置。从头像菜单点击「登录」，缺少账号配置时会提示导入管理员提供的公开服务器 JSON。核对地址并保存后，填写账号和密码。公开配置会在应用重启后恢复。「验证连接」核对配置对应的 HTTPS 健康端点或账号服务实例。登录身份来自当前受认证会话。

- **普通账号。** 导入仅密码监听的公开配置，再输入账号 ID 和密码。配置包含该监听的 `account_authority` 和 `account_deployment`。
- **本机管理员。** macOS 和 Android 可导入管理配置，再输入管理员邮箱或账号 ID 和密码。使用管理监听自己的 `account_authority`、`account_deployment` 和 `account_role: "administrator"`。[管理服务装配](#远程管理与受信部署计划)

配置中的 CA、证书指纹和吊销信息用于验证服务器。客户端证书准入部署使用下文的 CLI 入口。普通账号的初始认证最多 15 秒，会话最长 900 秒。显式退出发送 `logout`，服务端断开或到期后界面恢复未登录。

Windows 客户端可在「设置 → 连接」中导入部署方提供的公开 JSON，经「配置 → 验证连接」检查服务器。同一份文件也可在安装目录中通过 PowerShell 检查。

```text
.\ekdys-cli.exe server check-public "C:\path\server-profile.json"
```

输出 `"transport":"ready"` 表示配置所选的 HTTPS、普通账号或管理员端点已通过连接核验。该命令无需账号凭据。

本机回环验证使用 `python3 -m scripts.checks.client account`。验证创建合成账号、TLS 证书及密文配置，使用 macOS 原生通道连接实际 CLI 与回环服务。实际插件的账号长连接和业务终端由各插件提供验收入口。 [插件目录](../../plugins/README.md)

## 客户端证书开关与审批

测试及私网部署可在普通账号监听命令追加 `--password-only`。向用户分发一份可信公开服务器配置，除原服务器字段外，附上该账号监听返回的 `account_authority` 和部署方选定的 `account_deployment`。用户在 macOS 或 Android 导入这一份公开配置后，只需输入账号和密码。文件可分发给同一部署的用户，其中只放公开验证材料。账号密码、客户端或服务器私钥、配置加密根、管理凭据各自通过私密渠道交付。账号协议端口由 CLI 通过原 TLS 和账号协议核对实例。普通账号监听使用 `--serve-user-session … --password-only --reconnect` 可在同一有界服务实例内接受客户端重启后的恢复。该选项沿原 900 秒上限及独立当前状态，最多接入 64 次，单次只服务一个账号连接。仅进行本机命令行操作时可使用 `ekdys-cli server terminal login-password-only ABSOLUTE_RECORD PROFILE CURRENT_SHA256`。

启用动态审批时，部署方编排本机账号申请、管理员查看待审记录和审批，再使用 `--serve-user-session … --approved-client` 按批准证书启动。管理员可用下列命令处理精确申请，或用现有设备撤销入口清理已批准证书。

```text
ekdys-server setup users inspect ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
ekdys-server setup users decide-client-certificate ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID GENERATION FINGERPRINT approve|reject
ekdys-server setup users revoke-devices ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID
```

账号设备相关的待审批记录和证书指纹归服务端账号目录。账号停用、密码轮换和邮箱找回会清除客户端证书申请与批准记录。单台设备卸载时应从管理流程明确撤销对应代次。账号及插件数据各按所属服务端生命周期保存。完整参数和边界见[账号契约](../contracts/host/accounts.md#可选客户端证书要求)。

## 私密终端账号操作

```text
ekdys-cli server terminal login-password ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server terminal login-device ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server terminal register-device ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server terminal revoke-device ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server terminal rotate-password ABSOLUTE_RECORD PROFILE CURRENT_SHA256
```

这五个入口供操作者本人在前台私密终端使用；GUI继续使用结构化接口，不模拟按键。输入配置根、准入包／实例、独立选定的当前目录实例／部署／本人ID及客户端证书链公开文件；TLS私钥以PEM原字节的hex在禁回显终端输入，不读取普通私钥文件，不保存凭据。网络两端仍须由受信部署方预先选择相应的独立mTLS用途及精确证书，不是任意地址的公开登录服务。

密码登录、登记／撤销和轮换另输入原64字符随机密码。设备登录只输入已登记代次／公钥；设备登记输入公钥。CLI先核对挑战，再显示公开签名消息hex，独立签名方核对并签名后只回输128字符签名；设备私钥始终不进入CLI。密码／设备登录后只接受whoami和logout，最多32条命令，退出销毁本连接会话。

登记／撤销和轮换先显示prepared候选；保存recordHash后准确输入同一摘要才提交。轮换新密码只向当前私密终端交付一次，随后要求SAVED确认；取消／丢失保存确认仍可能已经提交，必须按unknown对账，不能再次自动轮换或取回密码。终端滚动历史属于操作者保管范围，应关闭录屏、共享及终端记录。

材料收集受900秒父期限约束，网络开始后签名、whoami／logout、提交确认及新密码保存确认都受同一原15秒期限，等待人工输入也不会刷新。到期须显式重新发起新操作，变更unknown先核对原／候选；失败不换服务器、不切P2P、不重放。账号或配置来源变更使旧结果失效。成功变更后的关闭／终端恢复失败保留unknown_cleanup_failed。完整边界见[人工账号契约](../contracts/host/accounts.md#受限账号的私密人工终端)。

开发验证入口为`python3 -m scripts.checks.account_terminal`：构建同源CLI／server与测试程序后执行18场景，保留实际程序摘要，失败及遗留进程使检查失败。只使用Unix控制PTY、127.0.0.1和可丢弃合成账号；该入口已接入Product checks，GitHub实际运行状态另验。

## 共享媒体对象路由

可信server装配可将原preview-media请求接到`AdministratorSession::serve_shared_media_preview`，复用原账号密码、TLS用途、精确记录请求及CLI密文收据；操作者和远端用户无需为共享模式增加argv、namespace、包摘要或授权令牌。原`UserDirectory::serve_media_preview`继续只允许本人私密Store。

共享对象由可信装配从已准入Package、已打开`media:` Store和Request构造，授予／撤销使用原管理员会话与账号目录的`prepare_media_permission`、候选摘要确认和唯一提交；查询复用原users inspect私密输出。人工授予／撤销及归档入口见[共享媒体政策的私密终端](../contracts/host/accounts.md#共享媒体政策的私密终端)，共享对象政策由该本地私密入口管理；远程服务管理另见[远程管理与受信部署计划](#远程管理与受信部署计划)，其会话不自动取得任意对象政策操作。期限、格式、容量、错误与恢复统一见[账号契约](../contracts/host/accounts.md#共享媒体对象授权与撤销)，媒体安全边界见[媒体契约](../contracts/host/media.md#共享媒体对象的受限远端预览)。

## 远端注册、找回与换邮箱

私密人工入口复用原加密服务器配置。操作前独立准备服务器实例、部署ID和已被服务端精确准入的客户端证书；首次注册无需已有账号密码，但仍须满足该客户端／来源准入。

```text
ekdys-cli server terminal register ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server terminal registration-status ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server terminal recover ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server terminal change-email ABSOLUTE_RECORD PROFILE CURRENT_SHA256
```

终端收集所选服务器、邮箱和 TLS 材料。自助注册默认先提交审批申请。待审回执结束本次 CLI 操作，邮件服务无需发送验证码。`registration-status` 用同一份信任配置查询原申请。管理员批准后，申请人继续 `register` 进入验证码步骤。查询不会发码，有效期内的重复请求只允许一次发送。关闭审批后，新申请可直接进入验证码步骤，已提交申请保留原决定。换邮箱另需本人 ID 和当前密码。注册在验证码步骤输入并确认自选密码。验证码验证后须确认完整候选摘要，注册成功后使用邮箱和自选密码登录。终端找回和换邮箱的凭据只向私密终端交付一次。投递未知和提交结果未知分别沿原对账流程处理。全过程最长 300 秒，单请求 15 秒。

受信程序可使用 `ekdys-cli server email RECORD PROFILE CURRENT_SHA256`，图形注册调用 `ekdys-cli server register-public CONNECTION_SHA256`。Unix 两个入口都使用同 UID 匿名套接字。Windows 的 `register-public` 使用直接启动者传入的两条私有异步字节管道，分别核验当前用户访问权限、读写方向和创建者。各平台共用加密帧、期限及绑定当前服务器选择的 TLS 注册流程。Windows 图形前端接入另行验收。待审时 tag2 返回 `{"state":"pending-approval"}`。注册暂时无法发码时，tag2 返回 `{"state":"email-unavailable"}`。进入验证时，tag1 先返回 `verification-required`，随后接收加密 `{code}`（注册必须附带 `newPassword`）。若同一验证码仍可更正，tag1 返回 `{"state":"verification-retry"}` 并接收下一次手动输入。猜测额度耗尽时 tag2 返回 `{"state":"verification-ended"}`。候选回执为 tag1 的 `prepared/recordHash/revision`，确认仍使用加密 `{record_hash}`，tag2 交付经核对的账号回执。注册回执含 ID、角色、记录摘要与修订。[账号契约](../contracts/host/accounts.md#认证客户端的远端邮箱流程)

服务端命令为：

```text
ekdys-server --initialize-registration-approvals APPROVAL_FILE DEPLOYMENT
ekdys-server --serve-user-email USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM APPROVAL_FILE [WORKFLOWS SECONDS]
ekdys-server --serve-registration USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM APPROVAL_FILE [WORKFLOWS SECONDS [--login [--publish-services]]]
```

在独立私有目录初始化审批文件。初始化和两个监听器均在 `registration-approval-key-required` 时经匿名监督通道接收同一独立随机根 32 字节。邮箱监听先绑定账号目录的独立当前状态，再打开审批文件，随后读取邮件根及邮件当前状态材料。管理监听在管理员当前状态和可选公告根之后读取审批根，参数为 `--registration-approvals APPROVAL_FILE`。两端由部署方选择同一部署和审批文件。管理员从客户端的「用户 → 服务器管理 → 用户管理 → 注册审批」或私密管理 CLI 的 `registration` 操作处理申请和策略。审批页的「验证码邮件」可编辑并预览自助注册邮件。私密 CLI 使用 `get-mail-template` 读取最新修订，`set-mail-template` 输入包含 `operation`、`revision`、`template` 的完整 JSON 后确认。字段和恢复默认见[管理协议](../contracts/host/accounts.md#注册审批)。

账号和邮件绑定完成后读取监听 IPv4 4 字节、端口 2 字节、客户端叶摘要 32 字节、允许来源 IPv4 4 字节、原 TLS 四段材料及 CRL 摘要。返回 `ready/address/instance` 后，同通道维持监督寿命并接收候选及提交回执。省略预算时每实例处理一个流程。部署审批时使用多个流程预算（1 至 256）和服务寿命（1 至 900 秒），为申请及批准后的验证预留请求。此模式在 TLS 材料后读取附加准入条数 1 字节（0 至 31），每条为 IPv4 4 字节和叶摘要 32 字节。所有流程复用账号目录、邮件和原持久预算，关闭时回收监听及目录 lease。真实服务商投递资格单独验证。

`--serve-registration` 的监听帧依次为私网／回环 IPv4 4 字节、端口 2 字节、允许来源 IPv4 4 字节，以及服务端证书链和私钥的两段 `u32be` 长度与对应字节。独立注册模式的显式寿命最多 1800 秒。

### 注册和登录共用目录

同时开放普通账号注册和登录时，在 `--serve-registration` 的流程数和秒数后追加 `--login`。监督方在注册 TLS 材料后再写入登录 IPv4 4 字节和端口 2 字节。两端使用同一绑定 IPv4、同一证书和同一允许来源，端口分别配置或填 0。选用此模式时服务寿命上限为 900 秒，注册流程数为 1 至 256，登录按[网络准入策略](../contracts/host/accounts.md#网络准入与在线用户详情)并行服务。注册达到自己的流程上限后，登录仍可服务到监督期限。登录服务自动发布同一目录的注册监听坐标。部署监督方可追加 `--publish-services`，在登录地址后通过同一私密通道提供一段带 `u32be` 长度的公开 JSON（最多 1024B），可含 `administrator` 的 `{authority,port}`。管理和账号监听使用同一公开主机、IPv4、证书和部署。管理坐标只向同主机来源公布，管理监听器独立验证身份与来源。

`ready` 中的 `address` 是注册地址，`loginAddress` 是普通登录地址，`instance` 是两端共用的账号目录实例。用登录地址的端口作为公开配置的 `origin` 端口，用注册地址的端口填写 `registration_port`，将同一个实例分别填入 `account_authority` 和 `registration_authority`。监督方沿原匿名通道保留 `prepared` 和 `committed` 回执，并从受控保管方取得重启所需的账号目录摘要。关闭监督通道一并回收两端并释放租约。应用插件服务的独立部署仍见[账号插件监听](#独立应用进程的账号插件监听)。

## 远程管理与受信部署计划

```text
ekdys-cli server terminal manage ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-cli server manage ABSOLUTE_RECORD PROFILE CURRENT_SHA256
ekdys-server --serve-admin ADMIN_FILE DEPLOYMENT ADMIN_HASH REQUESTS SECONDS
```

人工CLI无回显读取原Registry根，选择服务器ID、独立管理员instance／部署／ID、固定动作及管理员密码，使用独立准入客户端证书和私钥；变更须准确输入显示的确认摘要。结构化入口使用同一认证加密本地协议，供受信客户端运行时调用。具体动作及unknown规则见[管理契约](../contracts/host/accounts.md#远程管理员与服务监督)。普通账号和插件不能调用这些操作。

macOS 本机验收使用 `--serve-admin … --password-only`，绑定回环或指定私网 IPv4，并核对部署方选定的客户端来源地址。寿命参数上限为 3600 秒。部署方可提供一份公开 JSON，包含 `id`、`origin`、`address`、`certificate`、`crl_sha256`、`roots`、`crls`，以及管理监听的 `account_authority`、`account_deployment`、`account_role: "administrator"`。导入后用管理员账号和密码登录，进入「用户 → 服务器管理」。若当前服务应用声明 `ui.administration`，管理员可加载操作清单并按管理确认流程执行。远程管理继续使用上面的双向 TLS CLI 命令。部署方为管理监听登记独立服务器条目，并配置准入的管理员客户端证书与私钥。

签名安装可以启用管理员远程检查及更新，安装配置和停服顺序见[托管服务端更新](updates.md#管理员远程更新托管服务端)。

服务端受信监督方建立同UID匿名双向socketpair，输入管理员根32B；收到owner=administrator的activation-required后，在独立状态服务显式激活该管理员实例，再交付[当前客户端材料](../contracts/host/current-state.md#远端账号启动的绑定协议)。随后输入u32大端长度和严格计划JSON：

```json
{"serve":["--current-files","DEPLOYMENT","REVISION","MANIFEST_HASH","SECONDS","--serve","ORIGINAL_PUBLIC_ARGUMENTS"],"publication":null}
```

示例中的占位内容必须替换为原命令各自独立argv元素，不能将多个参数拼成一项；计划只含公开选择。publication非null时必须为`{"arguments":[原保护前缀和发布参数],"serve":[原保护前缀和后继启动参数]}`。插件发布的包路径与后继启动选择一致。没有应用的部署显式使用 `serve: null`。移除全部插件时，后继 `serve` 为 null，发布参数在状态摘要处结束，签名候选的插件授权列表为空。发布模式限定--publish-packages／--publish-credentials／--publish-authorization，全部部署必须与管理员相同，服务计划须使用原持久授权或保护启动凭据。计划最多64KiB，每组最多32个参数、每项最多4096B，不允许换行／NUL。计划摘要由共享plan_hash对精确原始字节计算；发布摘要使用域`Ekdys managed publication\0\x01`和按arguments／serve字段顺序编码的Publication对象。不能只依据服务回复中的摘要作独立确认。

双向 TLS 模式在计划后读取监听 IPv4 4 字节、端口 2 字节、准入客户端叶摘要 32 字节、允许来源 IPv4 4 字节，接着是 roots、CRL、chain、key 的长度帧和独立 CRL 摘要。仅密码模式读取监听 IPv4 4 字节、端口 2 字节、允许来源 IPv4 4 字节，接着是服务端证书链与私钥的两段 `u32be` 长度以及对应数据。只有管理员当前状态与计划验证成功才返回 `management-ready`。根、TLS 私钥、签名及启动钥通过本机匿名监督通道交付。

管理期间，监督通道继续保持开放。每次启动／发布先收到control-manifest-required，输入u32长度＋精确清单；随后control-files激活请求，显式激活后以长度帧交付该子进程的当前客户端材料。startup或management-confirmation中的原consent／控制挑战／授权候选继续由受信控制方审核，回复也是u32长度＋原协议字节；授权候选必须独立保存原密文及摘要再确认。发布收到publication-input-required后输入原发布钥与签名候选字节，监督器负责关闭该子进程输入并检查正常退出。

部署者可通过受信渠道交付已独立核对的插件发布计划摘要。管理员在「服务器管理 → 插件管理」查看当前包。打开「添加插件」或插件卡片中的对应更新／卸载菜单，核对变更预览、填写计划摘要并分步确认停服与发布。后继启动计划仍须与发布后的独立当前状态一致。需要新选择时，部署方经监督通道提供原计划，管理员使用 `select-plan`。插件发布回执成功后，可在服务器管理页显式启动。

需要加密存储的插件使用 SQLCipher 构建。先按[存储装配](m2/storage.md)初始化应用数据库，再将精确存储引用列入控制文件清单和 `--serve` 参数。启动后通过管理员 CLI 执行 `open-storage`，本机监督通道收到 `storage-key-required` 后按[管理契约](../contracts/host/accounts.md#远程管理员与服务监督)供钥。分别执行 `approve-application`、`approve-storage-read`、`approve-storage-write` 和 `start-application`。重启后重新打开数据库并确认本次运行的权限。

### 运行日志与服务恢复

管理员在「用户 → 服务器管理 → 运行日志」按日期、级别或关键词筛选，用 `#2.14` 精确查找事件。翻阅历史时暂停跟随，回到顶部或点击播放按钮继续。清理前核对跨页匹配总数。

- **保留量**　管理服务默认保留 512 个加密分段，写满时约 4 MiB。调整时将 `--log-pages 1024` 放在 `--serve-admin` 的密码、邮箱选项之后和公告等选项之前，重启管理服务生效。调小上限会轮转最旧的分段，无法恢复。
- **异常停止**　按 `service-exit` 查找对应记录。核对配置和账号目录后，点击「启动应用服务」。出现 `account_directory_selection_unknown` 时，先由部署者核实目录修订及摘要，重新选定启动计划。原有待执行维护计划失效。

[管理服务与日志契约](../contracts/host/accounts.md#远程管理员与服务监督)

### 装配管理页用户列表

在 `--serve-admin` 的公告与注册审批参数之后添加 `--user-directory FILE INSTANCE`。`FILE` 为已启用的普通账号加密目录绝对路径，`INSTANCE` 为部署方独立选择的当前目录实例。收到 `user-directory-key-required` 后，经私密监督通道写入目录根 32 字节，再写入该目录当前权威的原认证客户端材料，最后继续原管理计划。目录列表每页最多 16 个账号，仅返回 ID 和启用状态。文件、预算或独立当前状态未通过核对时，该请求返回目录不可用。

### 装配服务器公告

部署方在单独的 0700 目录选择绝对公告文件路径。使用可信本机监督通道启动 `ekdys-server --initialize-announcements FILE DEPLOYMENT`，收到 `announcement-key-required` 后写入独立随机根 32 字节，再结束输入。成功收到 `announcement_initialized` 后保管该根。

为 `--serve-admin` 和同部署的 `--serve-user-session` 命令指定 `--announcements FILE`。原当前状态装配完成后，分别在 `announcement-key-required` 提示时通过本机匿名通道交付同一公告根，再继续原管理计划或监听参数。遇到缺少标题的旧公告快照时，在新路径初始化规则文件。管理员可在客户端配置标题、发送时间和收件人，或在人工管理 CLI 选择 `announcement` 后执行 `create`、`list` 或 `remove`。CLI 的定时输入为 UTC Unix 毫秒。定向发送要求接入同部署的账号目录。见[公告协议](../contracts/host/accounts.md#服务器公告)。

文件变化后，受信控制方核对并保管current-files收据，使用新修订／清单摘要和原域期待值组成新计划。远程管理员选择select-plan并确认精确原始计划摘要，监督方只在plan-required时提供同一计划。该步骤不会自动读取磁盘学习“最新”，也不会重新授予权限。监督器寿命结束、连接失效或未知操作结果会关闭监听、停止并回收自己持有的服务进程；它是有限受信部署入口，持续运维须另外安排明确的收据保管与下一次激活。

本机管理员／恢复、配置／包发布、授权历史和供钥命令同样可使用[保护前缀](../contracts/host/current-state.md#精确控制文件范围)。未加前缀的旧本地参考命令仍只使用静态独立摘要。当前没有真实独立存储环境，回环测试只证明代码、协议、拒绝与恢复行为，不能证明应用盘和状态盘整体快照回滚后的全局撤销。

## 独立服务进程的插件媒体装配

通过`ekdys-server --help-media`查看入口；可选media构建使用原受保护服务模式：

```text
ekdys-server --current-files DEPLOYMENT REVISION MANIFEST_HASH SECONDS \
  --plugin-media USERS DEPLOYMENT USER_HASH USER_ID MEDIA_WORKER BACKEND BACKEND_HASH \
  --serve [原存储及授权参数] CERT KEY CONFIG CHECKPOINT ROOT CONFIG_HASH WORKER APP [EXT]
```

外层控制文件激活后，先通过原匿名同用户socket交付账号目录根32B，接收目录activation-required并独立激活；输入原current客户端材料，再输入监听IPv4 4B＋port2B＋准入客户端证书摘要32B及原四段TLS材料／CRL摘要。收到media-ready/address/instance后，继续原服务启动密钥、签名控制认证及逐项同意，不重新创建Host或Store。清单须包括所选账号目录、尝试预算、配置／检查点、存储引用及适用的授权／启动文件，按原角色逐项选定；账号目录自身仍另绑定独立current。

受信控制方沿原命令批准app、storage read及media，显式open storage后发送`preview media`，才由原actor接受一次账号认证预览。`approve media`和`revoke media`共用原逐次同意／持久授权事务；保存Allow或媒体装配不自动授予能力。启动配置须含所选账号的稳定subject，Store命名空间必须为该user。原3秒控制期限与Engine一秒请求期限继续生效；CLI使用原`server preview-media`密文接口。一次listener交付后关闭，后续请求须由部署方重新明确装配；不将此有限入口称为完整播放器或长期流式媒体服务。其他普通命令及服务退出可继续正常处理，未使用的媒体目录和listener由原actor持有并随服务显式关闭；管理队列只传递操作意图，过期或撤销的请求不转移这些资源。数据库本体仍归Store管理，独立控制文件清单选择存储引用，不复制数据库摘要权威。

Linux实际解码按原隔离资格验证；macOS装配不取得解码资格，允许路径在原平台检查处返回media_platform_unqualified。运行结果及完整进程证据以进度为准。
