# 原生程序更新

版本：1。原生更新核心于 2026-11-18 完成实现者复核。适用于本地操作者和显式配置的管理员监督进程。各平台验证及正式发布资格见[进度](../../development/history/server.md#原生更新与cicd)。

## 权威与输入

`ekdys-update`独占原生发行记录验证、候选目录与当前选择事务，server与CLI使用同一入口。更新不执行安装脚本，不调用shell／sudo，不改变账号、Host权限、密钥、业务配置或数据。独立Ed25519发布公钥由操作者提供，不能从下载内容学习；已有安装的当前记录必须在同一公钥下有效。首次安装须独立核对发布公钥及候选摘要。根轮换、签发根治理、全局撤销及独立防磁盘回滚尚未实现，不将签名或同用户目录lease冒充这些保证。

公开发行记录恰包含format=1、version（规范三段数字产品版本）、sequence（1..u64最大值）、target、flavor、sourceRevision、issuedAt、expiresAt、files。target匹配实际Rust目标三元组，flavor匹配reference或sqlcipher编译类型；禁止把SQLCipher构建静默换成不含存储的reference构建。sourceRevision为CI的完整40位提交或本地working-tree；正式发布拒绝working-tree。不可变发行记录有效期最多365天，候选在开始、同步后及选择前重新核验墙钟与单调期限。files恰为ekdys-cli、ekdys-server、ekdys-worker、ekdys-key-provider四个固定名称，各含name、bytes、sha256；每项1..64MiB，总和不超过128MiB。未知／重复字段、重复名称、非法摘要或越界拒绝。正式发行标签采用 `v<版本>`，各目标／类型以独立附件名共存。签名覆盖`Ekdys native release`、NUL、字节1、原记录长度u64大端及完整原JSON字节，先验签再解析；不复用插件签名域。较长的产物验证窗口不证明全局最新，短期当前选择及撤销根治理仍须另验；不得把GitHub列表或签名有效当成这些资格。当前已安装记录过期不禁用程序，但禁止用它作为新候选。release.json与release.sig是权威输入，另生成供人工查看的SHA256SUMS；无签名摘要清单本身不授予信任。

## SQLCipher发行布局

SQLCipher发行仍采用上述四个固定程序及原签名格式，数据库后端静态并入程序字节，不增加可由安装目录任意发现的动态库或插件搜索路径。`scripts/build/native_release.py`消费独立核对的官方原生库前缀、`libsqlcipher.a`及`sqlite3.h`摘要，构建前／后均核对原生输入，固定工具链、锁定离线依赖和原release profile；构建出的CLI／server须实际报告同一sqlcipher类型，类型不符不创建候选。reference类型沿原路径独立构建，不能相互更新。

候选准备前检查四个实际程序的原生依赖：本机Darwin仅接受`/usr/lib/`及`/System/Library/`中的系统动态库，不接受`@rpath`、工作区／下载目录或非系统SQLCipher路径；本机Linux musl要求无动态解释器及NEEDED依赖。依赖报告格式、检查工具或对应目标资格缺失时拒绝SQLCipher打包，不能静默切成reference。检查不执行安装脚本，不修改原始库／头、候选程序、RPATH或签名；原逐文件大小／摘要与复制稳定性继续复验。静态库字节由实际程序摘要纳入原签名，依赖报告只是构建诊断，不是额外信任根。

原生依赖准备由`scripts/build/sqlcipher.py`负责：仅当前已核对的macOS本机CommonCrypto目标，固定官方SQLCipher4.20.0来源、归档SHA-256及原编译保护选项；先完整核验归档，再有界展开并构建静态库／头文件。操作者可显式提供离线归档，或显式选择固定HTTPS下载；帮助与非法参数不创建目录或发起网络。输出目录必须新建，源码／构建失败保留资料且不生成成功收据，不能覆盖／修复旧前缀；收据已写但结果输出失败须明确报告已写状态，不自动重建。原进程组监督器拥有configure／make／编译／归档命令，每条180秒，退出后遗留后代视为失败；启动／回收失败、超时及非零退出分别报告错误码、阶段、适用退出码和日志位置，完整[错误目录](../../development/updates.md#构建错误与定位)由构建说明维护。固定HTTPS下载采用60秒操作期限并在读取前后复核，不接受期限后返回的结果；系统DNS／阻塞IO不因此取得可强制中断的硬实时保证。

成功后输出固定格式的receipt.json，绑定目标、官方源码身份、编译配置及实际库／头／pkg-config／许可证摘要。`build_native_release.py --native-receipt RECEIPT`可消费由受信本机构建流程产生的收据，先独立核对固定源码身份、配置、实际文件及当前目标，再沿原静态发行构建和候选校验；构建后再次核对。它与显式前缀／两个独立摘要输入互斥。收据是本地构建记录，不是发布签名、远端来源证明或全局最新权威；不信任外部候选自带的收据。当前CI只为macOS增加原生完整八阶段及sqlcipher候选，Linux reference继续原流程；Linux musl及其他目标的自动原生准备仍待资格。

此布局不证明系统库无漏洞、可执行文件平台签名／公证、独立全局current或其他OS资格。原生库来源与许可证、目标平台、真实CI及正式签发仍须分别核对；工作区候选的working-tree身份不能用于正式发布。构建工具的600秒监督不改变原更新120秒、SQLCipher验收240秒或性能门槛。

## 命令与传输

服务端独立发行使用 `server-v<版本>` 标签。它与对应 `v<版本>` 标签指向同一源码提交。四程序签名包在服务端发行交付，CLI 和服务端共用该签名包。签名、逐文件校验和安装序号沿原规则执行。

两个程序均提供`update --help`、`update build-info`、`update verify-local PUBLIC_KEY SOURCE EXPECTED_CANDIDATE`、`update status PREFIX PUBLIC_KEY`、`update check-local PREFIX PUBLIC_KEY SOURCE`、`update apply-local PREFIX PUBLIC_KEY SOURCE EXPECTED_CURRENT EXPECTED_CANDIDATE`、`update recover PREFIX PUBLIC_KEY EXPECTED_CURRENT EXPECTED_CANDIDATE`。build-info返回当前工具的实际版本、目标及类型；verify-local验证完整候选但不执行或安装。无当前版本时EXPECTED_CURRENT为none，否则为完整发行记录SHA256。check只读，展示候选摘要、序号及是否有更新；apply要求操作者准确确认两份摘要，不因check成功自动安装。recover只消费明确选中的既有完整候选，不能扫描、猜测或重放业务操作。正常检查不会后台自动轮询或更新。

网络命令`check`／`apply`以HOST IPV4 PORT ROOTS_PEM CRLS_PEM PATH代替SOURCE，apply最后仍需两个期待。固定IPv4及TLS1.3完整链／域名／CRL验证，地址及路径由本地操作者选择，禁止URL凭据、跳转、HTTP回退、解码、自动重试及镜像切换。目录内release.json、release.sig及四个固定文件逐个下载；签名、元数据和精确大小先于候选选择验证。整个操作120秒，包括下载及提交前复核，不刷新父期限；文件系统调用不因此获得硬实时中断保证。内存只持有一份有界二进制，下一文件前释放。网络不能提供信任根、安装路径或脚本。

`check-github`／`apply-github`默认查询 `verloren-droom/Ekdys` 的 Releases。显式设置来源时接受`https://github.com/OWNER/REPO`（允许.git后缀）及独立ROOTS_PEM／CRLS_PEM，另外可显式提供API_IPV4／ASSETS_IPV4；显式地址和 DNS 结果均须符合公网 IPv4 策略。缺省由系统 DNS 各选首个符合策略的地址，套接字直接使用已验证地址，解析前后复核原期限，不对解析失败或地址失败自动轮换。系统DNS与文件I/O不因此具备可强制中断的实时保证。SSH、git协议、GitLab及任意仓库树网址拒绝，不clone或执行源码。只查询固定api.github.com的最多20个Release、262144B元数据、每Release至多64个asset，选择包含当前 target／flavor 记录的非草稿非预发布 `server-v<版本>` 标签中数字版本最高的一项；这不是独立全局最新证明。六个文件映射为release-TARGET-FLAVOR.json／.sig及NAME-TARGET-FLAVOR。资产仅按同仓库API的正整数ID获取，最多一次明确到release-assets.githubusercontent.com的HTTPS跳转，不接受其他主机、端口或凭据。只有该适配允许有界HTTP chunk framing，最多4096块、无扩展／trailer、不与Content-Length混用；普通HTTPS路径仍拒绝chunk及跳转。GitHub地址提供定位，全部签名／摘要／版本及本地floor仍独立复核；API限额、缺少本平台或元数据超限明确失败。

## 安装与生命周期

PREFIX须已存在、属当前有效用户、权限0700且最终组件非符号链接；祖先及同用户并发恶意修改仍属操作者边界。每次更新独占打开的目录lease，运行中的托管server／CLI持有共享lease，更新遇到运行者明确拒绝。操作者先停止server并观察退出，再调用其update入口；不自动重启或搬迁活动会话。未托管程序不会凭此被停机或撤销。

候选位于PREFIX／发行记录摘要，create-only目录及固定普通文件，禁止链接／设备／脚本／任意路径，二进制0700、公开证明0600，不继承setuid／setgid。验证后逐文件同步、候选目录同步、根目录同步，再先原子发布并同步selection中的目标摘要，随后原子rename并同步current符号链接。selection是本安装owner的序号floor引用；current只可指向本根内的64位小写hex目录。两者不一致时status返回recoveryRequired，托管程序拒绝启动，不能继续运行旧路径。旧版本及失败候选保留，不自动清除或降级。程序从PREFIX/current运行；自身路径解析到已选目录后持有共享lease至退出，旧路径启动拒绝。worker由同一目录定位，四个工具一起选择，不能只替换CLI造成协议混用。

同序号不同摘要、低序号或低于已安装语义版本的候选拒绝。丢失／损坏selection拒绝，不自动建空状态；首次none只允许尚无selection或current的根目录。selection开始替换后的错误保守为update_commit_unknown；输出／释放lease失败保持未知或cleanup分类，不能回滚已选版本。status显式核验选定证明及全部文件进行对账，current缺失／不同则recoveryRequired；recover可用相同的EXPECTED_CURRENT和EXPECTED_CANDIDATE完成已选候选，或消费更高序号的完整候选向前恢复。候选过期时不能激活，仍可明确apply新签更高序号，期待绑定现有selection。旧版本保留是诊断／重新签发向前恢复材料，不允许直接把current指回低序号。硬盘快照整体回退与同OS用户绕过协议不在本地floor保证内。公开发行记录、摘要及选择不含机密配置；用户配置／业务数据仍由原加密owner独立持有，更新不读取或改写。

## 管理员更新托管服务端

部署方可以为单独安装的 `--serve-admin` 监督进程设置 `--native-update PREFIX PUBLIC_KEY ROOTS_PEM CRLS_PEM`。监督进程管理签名安装目录中的服务端，发布公钥、HTTPS 信任材料和安装目录由本地部署配置提供。管理员通过现有认证会话检查 GitHub 的签名发行，并确认当前与候选发行记录的 SHA-256。请求只包含两份摘要，下载来源和启动路径由本地配置确定。

检查可以在服务运行时执行。管理员先通过服务端管理停止应用服务，确认停止后应用更新，再通过原启动流程启动新服务端。更新沿用安装互斥、签名、文件摘要、构建序号和恢复检查，并在操作内复核管理员会话。监督进程本身及其管理会话在安装事务之外。超时或回执丢失时，重新检查当前发行与恢复状态，恢复通过本地原生更新命令执行。

## 验证出口

合法检查／安装／新版本切换与真实程序重启；错误签名、字段、平台、大小、摘要、过期、降序／同序异物、链接、运行lease、错期待、提交前失效、损坏／丢回执对账、明确恢复及新合法操作。CI构建不等于已签发可信发行，CD上传候选不等于生产部署；正式签名、保护环境审批、平台签名及真实发布分别取证。
