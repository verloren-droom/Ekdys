# 插件包来源与新目录发布

`ekdys-package` 提供来源坐标、归档校验与发布规则。CLI 的终端和图形桥接入口使用同一包获取流程。 [实现与验证范围](../../development/progress.md#当前结论与下一步)
- 对应R-29／O-16的受限交付；精确准入由[包准入契约](package-admission.md)唯一维护。精确选择的签名归档消费见下文；完整发布根治理、最新选择分发／撤销／防降级、私有仓库及跨平台升级安装尚未交付，不开放不可信代码。公开本地归档的预算和拒绝规则见下节；实现及验收状态统一见进度。

## 输入与可信选择

本契约中的“包”均指插件包；Package是已准入的不可变插件制品，运行插件／实例仍由原Host管理。统一术语见[架构](../../architecture/overview.md#插件组件与宿主能力)。

本契约提供公开插件包准备原语，不决定服务器管理角色。终端的包准备工具只发布到指定新目录。服务端插件管理使用现有管理员认证、授权及受信部署计划，沿[账号角色](../../product/accounts.md#角色与权限)复核开始及提交。部署接口和两种管理入口见[部署说明](../../development/local-servers.md#远程管理与受信部署计划)。用户管理自己客户端的本地插件不强制登录，不要求额外管理员或安装审批权限；服务端部署由管理员管理。复用包处理代码不传递管理权，也不免除包准入、隔离及受保护资源的运行时授权。

客户端提供「本地安装」和「网络下载安装」。本地入口和管理页拖放自动识别构建目录、目录内的 `plugin.json` 及 `.tar.gz`／`.tgz`。网络入口接受公开 HTTPS 下的 `plugin.json`、`.tar.gz`／`.tgz` 和 GitHub Releases 链接。精确标签使用 `https://github.com/OWNER/REPO/releases/tag/plugin-SLUG-vX.Y.Z`。仓库 Releases 列表仅有一个可安装的客户端插件时自动取得该插件最新稳定版。存在多个插件时使用对应的标签链接。插件标识最多 80 个字符，使用小写 ASCII 字母及数字分段，段间以连字符分隔。版本使用规范的三段数字格式。

每个 Release 附带 `checksums.json`，以及按目标分别命名的 `SLUG-client-vX.Y.Z.tar.gz` 和 `SLUG-server-vX.Y.Z.tar.gz`。校验清单包含 `plugin`、`version` 与 `packages`，每个目标条目包含 `target`、`asset`、`packageSha256` 与 `archiveSha256`。发布者可只提供其插件支持的目标。宿主拒绝草稿、预发行、重复附件及身份或版本不匹配的插件包。

终端安装及显式 `package verify` 使用独立选择的 64 位小写十六进制包 SHA-256。图形安装中的预期摘要为可选项。通过读取待验包得到的实际摘要记录安装内容，第三方预期值则由操作者独立取得。CLI 的 `package fingerprint PACKAGE_DIR` 可计算本地构建包的实际摘要。包摘要按协议对带长度的原始清单和 JS 字节计算。清单中的长度和 SHA-256 将每项资源绑定到该包。归档摘要单独覆盖整个压缩文件；重新打包可以改变归档摘要，同时保持相同的包摘要。

CLI 使用内置 Web PKI 根在 `api.github.com:443` 核验 TLS 1.3，并将解析结果限制为公共 IPv4。按标签查询 Release，再以附件 ID 下载校验清单和目标包。每个附件请求允许一次到 `release-assets.githubusercontent.com:443` 的 HTTPS 重定向。其余目标、代理、私有仓库凭据以及明文下载均拒绝。

## 图形客户端安装

CLI 自动为 GitHub Release 选择客户端包。安装收据记录仓库、标签、包摘要及归档摘要。对于公开 HTTPS 的 `plugin.json`，CLI 根据已解析的清单在同一目录请求固定入口文件及必要的 `resources.bin`。请求使用同一已选公共 IPv4 地址和 TLS 身份。通用 HTTPS 下载与 GitHub 下载共用字节上限、取消和绝对期限。通用下载沿用固定长度及禁止重定向的响应规则。通用来源收据记录公开路径及可用的归档摘要，查询参数不写入收据。

图形安装提供一个可选 SHA-256。对本地和通用网络归档，输入整个压缩文件的摘要。对目录、`plugin.json` 和 GitHub Release，输入插件构建包的摘要。提供时须与对应内容完全相符，省略时界面提示，CLI 记录实际摘要并在启用前复核。目录所需的清单、入口与资源由适配层或 CLI 在一次选择后读取。系统按单文件授予访问权时，读取清单的同目录文件可能需要同一次流程的目录授权。取消选择不提交安装。启用时单独确认运行权限。[图形交互](client-ui.md#管理页工作区与外壳贡献)

## 获取、预算与所有权

CLI库的Control拥有一次15秒绝对预算并借用取消观察；所有请求共用期限，不因连接、第二个文件或发布刷新。网络owner按需创建一条连接，完成后关闭，再处理下一文件；没有后台线程、队列、连接池、重试或进程。TCP建连共用CLI内部的单socket／单次connect非阻塞原语，每次poll最多25ms，继续等待及交付前复核原控制；包获取仍按取消先于期限判错。SO_ERROR及已连接对端确认成功后恢复阻塞I/O；已连接读写每次最多50ms检查取消与剩余期限。描述符在既有executor准备门内完成close-on-exec设置和回读，门不包含网络等待；失败停止并关闭本次socket，不按窗口重复连接。单次等待窗口不代表OS硬实时；本地文件系统I/O没有硬期限，返回后仍复查原控制条件，不能据此宣称所有系统调用都被15秒强制中断。

连接独占socket及其超时设置，读写分别缓存上次成功设置的值；每次实际I/O仍先检查控制，临近原期限时缩短当前方向的超时，短超时只继续同次未完成I/O，不重新发起HTTP请求。TcpStream没有用户态写缓冲，flush只复核控制，TLS的实际写出仍由rustls沿同一受控写入口完成。HTTP头在固定8KiB缓冲内增量查找结束标记，仅重看跨片段所需的三字节；严格解析一次后，正文直接读入经长度上限核验的最终缓冲，只复制头部末次预读的不足1KiB正文，不在结束时搬移完整正文。正文读满后仍读取一字节探测并要求TLS正常EOF，截断、额外字节或未正常结束均不交付正文。该内存／系统调用整理不改变下载预算或包真实性要求，也不构成端到端性能资格。

Release 元数据最多 1 MiB，精确发布最多 64 个附件，校验清单最多 4 KiB，归档输入最多 10 MiB。读取附件前核对 GitHub 声明的状态、大小及 SHA-256，并复核下载字节的长度与摘要。清单中的目标归档摘要须与 GitHub 元数据一致。操作者填写包摘要时，先与校验清单比对，再下载归档。解压并校验实际包内容后复核包摘要、目标、版本、仓库和已声明的发布标识，全部通过才交给目录发布流程。

HTTP 下载接受有界 HTTP/1.1 正文，头上限 8 KiB／64 项，要求唯一十进制 Content-Length 及 identity 编码。拒绝截断、超额、尾随字节、Transfer-Encoding 和未经允许的重定向。TLS 认证和 GitHub 附件摘要提供公开发布的交付校验。需要独立发布者认证时，使用签名归档流程。

此入口只处理公开代码与公开来源坐标，不接收秘密、私有仓库令牌或业务数据；不能把它用作机密资料暂存。正式机密缓存继续走[数据保护](../../security/data-protection.md)。下载owner移交二进制正文缓冲，不将tar.gz转为UTF-8或写入临时文件；清单和脚本在下载后检查 UTF-8，资源按原始字节复核。

## 压缩归档

本地 `install local ... --archive ARCHIVE_SHA256` 使用操作者提供的独立归档摘要和包摘要，均为 64 位规范小写十六进制。GitHub Release 使用上节核验的附件摘要及校验清单。两种路径均在创建解压器前核对压缩字节的完整 SHA-256，完成有界解压后再核对实际包摘要。

压缩输入最多10MiB，只读普通文件，拒绝最终链接／非普通文件，打开后复核类型和长度，按上限加一检测增长；不按gzip声明长度预分配。包库使用成熟flate2的纯Rust后端校验gzip头／数据／CRC及长度，拒绝截断、损坏、多成员、尾随压缩字节；tar输出最多9.25MiB且不超过完整压缩输入的128倍。循环按至多4KiB输出观察原取消／绝对期限，超限仅在私有内存候选中拒绝，不交付部分文件。该边界不保证抢占任意底层系统调用或库内单次解压。

tar 接受 `plugin.json`、清单所选的单个入口和可选的 `resources.bin` 普通文件，每个仅一次，顺序不限，分别限 16 KiB、1 MiB 和 8 MiB。入口文件名和资源条目必须与清单相符。同时提供两种语言入口的归档拒绝。拒绝绝对／相对目录、`..`、名称别名、链接、设备、FIFO、稀疏文件、目录项、PAX／GNU扩展元数据、额外／重复／缺失文件及非零尾随内容。至少保留两个512B零结束块；其后只允许有界零填充。tar库仅用于解析与校验，不调用unpack，不拼接归档路径、不恢复归档权限／owner／时间，不向磁盘展开候选。

完整解压及结构校验后，将清单、脚本及可选资源移交包准入层，manifest严格解析一次；完整准入成功才沿原`publish_new`发布到新目录。公开来源收据记录归档选择摘要，不记录本地路径，不新增授权或部署选择。压缩输入由解码器借用。逐个核对条目类型、大小及剩余展开预算，再按已核验长度分配并填充条目。检查 TAR 结束块、零填充及 gzip 尾部后释放压缩缓冲，条目留在内存，发布流程只在完整准入后写入目标目录。取消／超额／认证／结构失败均不创建目标；发布后的未知结果及输出丢失仍按原发布契约对账。

网络获取、完整归档摘要核验、有界解压、准入及发布共用原Control的15秒绝对期限／取消观察；解码期间不重新下载、不延长期限。网络失败、摘要不符、超限或解码失败均不创建目标目录；GitHub 来源收据记录固定仓库、发布标签和压缩制品摘要。

静态拒绝码区分`package_archive_reference_invalid`、`package_archive_reference_mismatch`、`package_archive_rejected`、`package_archive_too_large`和`package_archive_invalid`；UTF-8、包准入、独立插件包摘要、取消／期限及发布错误沿原分类。支持范围为本地或固定GitHub坐标的公开tar.gz构建产物，拒绝仓库自动生成的源码归档、未经允许的下载域或重定向、zip／zstd 及私有资料，不运行构建／安装钩子。

## 客户端插件更新

插件清单通过可选字段 `repository` 声明源码仓库主页，GitHub 地址可附带稳定的发布标识，例如 `https://github.com/OWNER/REPO#release=chat`。同一插件的两个目标使用相同标识。具体的安装标签、归档或清单地址由安装入口接收，宿主将实际来源写入收据。初次通过 GitHub 安装时也可从收据取得发布标识。其他 GitHub 包缺少可识别的发布标识时返回 `plugin_update_unavailable`。GitLab 和自建站点可保留 HTTPS 仓库主页并安装，检查时返回 `plugin_update_unsupported_repository`。

检查由用户触发。CLI 从固定 GitHub API 读取最多三页，每页最多 20 个 Release。筛选同仓库、同发布标识的稳定标签，按各数字段比较版本，选择严格高于当前版本的最大值。没有候选时报告当前版本。候选经安装所用的附件和包校验，复核当前插件 ID、目标及完整发布来源。通用包准备和图形检查均报告候选版本、标签、仓库与包摘要。

每个 CLI 连接最多保留一个客户端候选。五分钟内可经用户确认安装，期间无需执行候选脚本。签名部署包使用其独立发行记录。服务器的图形检查提供候选信息，实际部署仍经管理员选择的签名计划。 [第一方插件发布](../../../plugins/README.md#开发插件) · [应用更新](../../development/updates.md)

初次发布覆盖使用原版本标签和重新构建的附件。使用旧开发版安装了分支来源包时，可先在原应用中卸载该插件，再用新版从原 Release 标签重新安装。同版本的覆盖附件通过显式安装取得。

CLI 目录的 `catalog.json` 按安装顺序保存最多 64 个精确包摘要。安装和更新先同步目标包，再原子提交目录选择。更新在原位置选择新摘要，并在选择持久后回收原包文件。选择提交前失败保留原安装。已切换但回收失败与选择状态未知以不同回执交付。GUI 收到选择未知或回收失败时，向 CLI 重新读取已安装列表；读取失败会清除旧列表并保留原操作诊断。若 CLI 已确认变更而列表读取失败，界面提示变更已保存并要求刷新。刷新只读取目录。相同候选必须重新经过检查和用户确认才能发起后续操作。只从目录选择加载组件，未选目录不取得执行资格。检查或取消时可以继续使用原实例。确认替换后释放原工作区；CLI 在同次加密记录提交中清除旧包和候选包在本机所有账号及未登录作用域的许可，然后选择新版。授权保管不可用时拒绝切换。若清除后目录提交失败，原包也须重新授权。卸载同样清除该摘要的所有许可，重装相同字节仍需重新申请。

插件库顺序、去重、更新身份检查、选择和回收属于同一个 Rust 库。Unix 沿既有私有目录锁和文件发布事务写入 `catalog.json`。Windows 事务使用本机 NTFS 私有目录和固定的零字节 `catalog.lock`，通过文件句柄持有独占锁，退出时释放。写入前核验选择结构，在同目录独占创建候选并同步，复核请求后通过候选句柄替换 `catalog.json`。提交前撤销只回收本次候选。尝试替换后无法确认结果时保留候选供核对。Windows 图形入口需要另行接入受控的 CLI 通道和权限保管。

工作区对选中的摘要持有共享安装租约，再核对当前目录和该包字节。更新和卸载在发布候选、撤销许可及替换目录选择前取得同一摘要的独占租约，持有到回收结束。活跃工作区使同一摘要的变更立即返回 `plugin_library_busy`，其他摘要可继续使用。打开工作区只读取现有目录。Unix 用目录锁实现租约，Windows 用 NTFS 目录句柄的访问共享模式实现，均随拥有者关闭而释放。

## 发布、失败与对账

Unix 和 Windows CLI 共用 `inspect`、`package fingerprint`、`package verify` 和 `package install` 的包校验。`inspect --json` 返回 `name`、`version`、`sha256`、包内容字节数 `packageBytes`、导航标题 `navigationLabel` 和多语言标题 `navigationLabels`，归档另含 `archiveSha256`，`package verify` 核对独立提供的预期摘要。归档先核对压缩字节，再核对包摘要。Windows 持有最终目录句柄，拒绝目录和固定文件的重解析点。祖先路径由调用方选择。拒绝时输出固定诊断并以失败状态退出。

目标必须是不存在的新目录，最终父目录由当前系统用户所有，不得是链接或允许其他普通用户访问。已有目录、文件、链接和失败候选均拒绝覆盖。祖先路径由受信操作者选择，同一系统身份及 Windows 系统管理员仍属于本地信任边界。

Unix 发布持有父目录句柄与协作独占锁，经相对系统调用创建 `0700` 目录。安装清单使用 `0400`，脚本和来源收据使用 `0600`。

Windows 目标位于本机 NTFS 卷。父目录 ACL 只允许当前用户、LocalSystem 或内置 Administrators 组，最终父目录重解析点会被拒绝。发布者保持已核对的父目录和新目录打开，新建目录与文件显式指定当前用户为所有者，并设置当前用户独占 ACL。文件以独占创建模式写入并同步。控制复核后，通过暂存清单的句柄改名为 `plugin.json`，禁止替换目标，再设置只读并同步清单。现有 Windows 测试覆盖目录与归档的安装和验读，卷级断电恢复仍需要专项验证。

先写脚本、可选资源、公开 `source.json` 收据和原始 `plugin.pending`。Unix 逐文件同步并同步目录，复核控制后以不覆盖的硬链接生成 `plugin.json`，再移除暂存名，同步目录和父目录。Android 通过禁止覆盖的原子改名发布清单。最终清单是可加载的发布点，候选目录在此前已经存在。插件执行环境仅接收已校验的脚本快照。Unix 和 Windows 读取托管安装时共用摘要复核、资源流式核验和有界图标读取。Unix 在单链接清单的已验证句柄上收紧旧的可写权限。Windows 核对该句柄的所有权、ACL、链接数及只读属性。`source.json` 记录格式版本、包摘要及来源坐标，供检查更新，执行摘要和运行权限由各自的宿主校验确定。

提交前失败或取消仅回收本次独占创建的对象，最多持有四个文件句柄。Unix 回收前以句柄核对名称对应的设备号和 inode，移除空候选目录后同步。Windows 通过所持句柄标记文件和空候选目录删除。回收失败返回 `package_publication_cleanup_failed`。Unix 发布后移除暂存名或同步失败，或 Windows 尝试提交后无法确认最终状态时，返回 `package_publication_unknown` 并保留候选。不完整目录、结果未知和已完成但丢失成功输出的候选都需先按独立摘要核对。重试必须选择新目录，或由操作者显式处理其已确认的候选。

成功输出`package_published`，只表示公开字节与来源收据已完成此处同步，不选择server部署、写入授权、请求同意、启动worker或恢复grant。终端输出失败仍保留已发布包；不得重试覆盖。`package verify DIR SHA256`重新按独立预期核对字节，仅输出`package_verified`，不证明先前断电的持久顺序、来源收据真实性或最新版本。要使用该目录，操作者显式沿既有组合预检、停机包发布和扩权重确认流程选择它。

错误为静态码，不输出正文、证书、源码或完整路径。来源／参考错误、网络／TLS／HTTP拒绝、超额、取消／期限与目标／清理／未知分别保留，成功输出丢失不能被误认为未发生。

## 精确选择的签名发布记录

本节定义本地签名归档的校验与安装。普通下载按其自身的来源和完整性规则验证。

受信操作者独立提供Ed25519发布公钥、发布记录的完整SHA-256及非零发布序号。三者在读取待验文件前检查；不得从包、元数据、旁文件、签名响应或下载内容学习。原始UTF-8 JSON最多4096B，先核对独立完整摘要，再验证Ed25519签名，然后严格解析为对象，无位置数组、重复／未知字段；签名消息为ASCII `Ekdys plugin release\0\x01`、原JSON字节数u64大端、完整原JSON。签名以128字符小写hex（64B）公共参数传入，没有发布私钥或自动信任登记入口。

记录精确包含`version:1`、非零`sequence`、`issuedAt/expiresAt` Unix秒、`pluginId`、`packageVersion`（规范三段数字版本）、`target:"portable-js"`及`disposition`。有效期最多86400秒，拒绝未来签发、过期、序号与独立选择不符及不支持目标。`disposition`为`{"status":"active","archiveSha256":...,"packageSha256":...}`或仅`{"status":"revoked"}`；撤销记录明确拒绝，不能用仍有效的旧签名绕过独立当前选择。包版本必须与实际清单版本相同。版本标识不充当发布序号。

认证的活动记录拥有归档／插件包摘要及单调到期边界。读取归档、有界解压、包摘要及插件ID／版本匹配和新目录发布沿同一15秒Control，重要阶段及manifest可见前复核同一记录到期／控制。开始时以系统Unix时间核验签发与期限，随后单调时钟阻止墙钟回退延长本次有效期，墙钟前跳亦可令其提前失效；时钟及独立选择来源仍是部署信任边界。发布后到期／控制失效按`package_publication_unknown`处理，保留候选，不删除或重放。运行仍须经过依赖、扩权确认及 Host 授权检查。

独立精确摘要与序号拒绝相对于**该次可信选择**的旧版本和撤销前元数据；调用方若继续使用旧可信选择，离线签名本身不能发现全局更新。当前没有自动最新目录、透明日志、阈值根轮换或独立防回滚保管，也不声称离线全局最新／所有旧副本撤销。已有server停机签名部署／恢复事务继续维护部署选择，不能由包来源适配器新增第二个配置writer。

`verify ... --release` 在 Unix 和 Windows 上以相同方式认证独立提供的发布记录，再核对插件 ID、版本和精确包摘要。使用 `--archive --release` 时先核对签名记录绑定的压缩字节摘要，再有界解码并核对包内容。两种核验均只读，沿单一 15 秒期限并在交付前复核记录仍有效。公开记录须为普通文件。Unix 拒绝末级符号链接，Windows 拒绝末级重解析点。信任输入始终来自操作者。

## 终端使用

```sh
ekdys-cli package --help
ekdys-cli package install local SOURCE_DIR NEW_DEST PACKAGE_SHA256
ekdys-cli package install local ARCHIVE_TAR_GZ NEW_DEST PACKAGE_SHA256 --archive ARCHIVE_SHA256
ekdys-cli package install local ARCHIVE_TAR_GZ NEW_DEST --release RELEASE_JSON SIGNATURE_HEX RELEASE_PUBLIC_KEY RELEASE_HASH RELEASE_SEQUENCE
ekdys-cli package install github RELEASE_URL client|server NEW_DEST PACKAGE_SHA256
ekdys-cli package verify PACKAGE_DIR PACKAGE_SHA256
ekdys-cli package verify ARCHIVE_TAR_GZ PACKAGE_SHA256 --archive ARCHIVE_SHA256
ekdys-cli package verify PACKAGE_DIR --release RELEASE_JSON SIGNATURE_HEX RELEASE_PUBLIC_KEY RELEASE_HASH RELEASE_SEQUENCE
ekdys-cli package verify ARCHIVE_TAR_GZ --archive --release RELEASE_JSON SIGNATURE_HEX RELEASE_PUBLIC_KEY RELEASE_HASH RELEASE_SEQUENCE
ekdys-cli package fingerprint PACKAGE_DIR
ekdys-cli package check-update PACKAGE_DIR [--sha256 PACKAGE_SHA256]
```

`install`统一新目录发布，`local`／`github`明确来源。本地安装时 `--archive` 明确选择 tar.gz 与独立归档摘要，`--release` 明确选择签名 tar.gz 与独立发布记录，两项互斥。`verify` 可检查目录或显式标记为 `--archive` 的 tar.gz，`--release` 从已认证的独立发布记录取得预期摘要。命令按明确指定的格式处理。`package --help` 列出适用语法。非法／缺失／冲突参数返回静态 `package_arguments_invalid` 及帮助入口，Windows 上尚不可用的包操作返回 `package_operation_unavailable`。

Unix 和 Windows 上均可对声明 GitHub `repository` 的构建或安装目录运行 `ekdys-cli package check-update PACKAGE_DIR`。命令只读，返回当前状态或候选的标签、版本及包摘要。存在 `source.json` 时，联网前核对目录及单硬链接收据的所有权和访问权限，并比对当前包摘要。服务端部署仍通过管理员确认的签名计划发布。

调用方可用 `--sha256` 传入此前检查所得的精确包摘要。命令在联网前核对所读包字节，摘要不匹配时返回 `package_reference_mismatch`，由调用方重新检查目录。

`RELEASE_URL` 使用前述精确标签链接。选择 `client` 或 `server` 获取对应附件，并提供独立取得的 `PACKAGE_SHA256`。在私有父目录下选择尚不存在的 `NEW_DEST`。GitHub 安装和更新均复用本地归档准入与新目录发布。

## 插件图标

插件可在 `resources` 中声明 `logo.png`，与其他资源一起放入 `resources.bin`。用于导航、列表和「关于」的预览限静态 PNG、每边 1–128 像素、最多 1792 字节，接受 IHDR、PLTE、tRNS、IDAT、IEND 块。名称仅标识包内资源。宿主仅从选定摘要的已校验包返回图标，不执行插件。

两端目录仅声明图标是否存在。实际显示插件图标的组件按需订阅，同一安装摘要共用读取，服务端另绑定管理会话、角色和服务代次。主题已提供图片、分组未展开或条目未显示时，无需提前读取包内图标。前台操作优先，图标请求不锁定界面。最后一个组件取消订阅后，尚未开始的读取取消，迟到结果丢弃。图标缺失、超出预览规格或单项读取失败时使用标题首字，保留已核验目录。传输层错误仍按通道契约处理。
