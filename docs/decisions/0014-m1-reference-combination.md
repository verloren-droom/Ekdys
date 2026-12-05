# ADR-0014：M1 参考组合与后续实现边界

- 状态：Accepted，接受已验证的第一方参考组合及明确拒绝边界；本轮M1有限验收见收尾核对，保留候选不因此取得产品资格。
- 核对日期：2026-11-05。
- 参考组合用于本机验证通用核心、强制加密与独立恢复。系统保管、正式账号和产品恢复策略分别验证。
- 关联：R-01/R-02/R-15/R-16/R-17/R-21、O-02/O-05/O-06/O-08/O-09；[参考范围](0010-m1-reference-environment.md)、[供钥](../contracts/host/key-source.md)、[存储](../contracts/host/encrypted-storage.md)、[worker](../contracts/host/worker.md)。
- 参考组合的验证范围见[收尾核对](../development/m1/closeout.md)。

适用范围：本ADR记录2026-11-05的M1参考选择与实测，日期、命令、结果及证据身份保持原值。当前实现及剩余出口以[进度](../development/progress.md)为准；后续产品接线按对应契约验收。

## 问题与约束

M1交付参考范围、相关技术选择、最小组合证据、关键契约与资源方案。正式身份/恢复、持久授权、完整OS沙箱及安装客户端各有M2–M4交付门槛，不能不断将完整产品实现累加为M1剩余。已经采用的组合仍须有实际接口证据，不能仅靠整理清单完成验收。

该表记录2026-11-05的本机macOS服务端、双Web上下文、精确产物准入第一方包及合成数据；应用通信仅IPv4回环HTTPS/WSS。事件数据在内存，真实数据库组合独立于产品入口。本机操作者、OS及构建工具属于信任基础，不承诺抵御已失陷OS或同用户调试者。

## 选项与证据

| 选择 | 有限决定及理由 | 证据与限制 |
| --- | --- | --- |
| 逐次worker＋Host最终授权＋VM/进程预算 | 采用当前第一方组合；保持独立故障、期限/取消及唯一直接child回收，不增加池或常驻执行器 | [worker记录](../development/m1/worker.md)覆盖正常/超限/在途撤权/取消与新操作；没有文件/网络沙箱或RSS硬配额资格 |
| 第一方服务端包＋固定受信Web参考呈现 | 当时采用的参考交付；精确准入JS仅在服务端worker执行，Web接收声明式数据并纯文本呈现 | 原交付、离线／更新、可见性及拒绝证据见[有限选择矩阵](../development/m1/reference-boundary.md#当前参考组合的有限选择)；不决定安装客户端／UI框架或当前产品入口 |
| 进程内Host与会话授权 | 采用当前参考语义：受信操作者经stdin明确批准，Host独占期限/代次，交付或提交前最终复核 | 新Host/进程默认无批准，数据库不恢复票据，重启不是恢复旧许可；正式批准/撤销账本由M2承接 |
| SQLCipher独立原生参考适配 | 接受此参考选择；成熟加密格式与Host/事务已有组合证据，数据库依赖保持在独立工具 | SQLCipher4.20.0、SQLite3.54.1、CommonCrypto、rusqlite0.41.1/sys0.39.1；目标绑定、最终授权、WAL单点恢复及事务故障见[存储记录](../development/m1/storage.md)，不是产品数据库或全部故障资格 |
| 独立高熵根与AES-256-GCM恢复封套 | 接受独立工具的有限恢复选择；恢复根与原DEK独立，数据库外预期目标/epoch由受信owner供给，完整认证先于开库 | 销毁控制器原DEK后两次新进程恢复原库、新Host未批拒绝及明确批准的新操作通过，35项新增拒绝保持旧文件；不提供根保管/备份/轮换、同epoch快照防回退或完整产品恢复资格 |
| Data Protection Keychain | 保留候选；Apple 签名／配置描述文件及成功供钥路径待验收 | [原生供钥记录](../development/m1/key-source.md)保留官方依据与实际拒绝；失钥拒绝旧库，不初始化替代数据，不从RAM备用供给；独立恢复的机制证据不补Keychain成功供钥资格 |
| sandbox-exec / sandbox_init | 否决作为新增长期隔离方案 | Apple当前已安装SDK的`sandbox-exec.1`明确DEPRECATED，`sandbox.h`标记No longer supported，均推荐App Sandbox；不为取得一轮通过引入弃用接口 |
| macOS App Sandbox | 接受本机独立native机制的有限实证，保留为worker集成候选 | 仅`app-sandbox=true`的ad-hoc app已完成四个实际旅程：控制组外部文件/回环连接可用，沙箱新取得文件/直接连接均EPERM，自有容器操作可用；显式传入的已开FD仍可读写，不传时EBADF。该证据不授予生产JS worker隔离或不可信开放资格 |

SQLCipher及绑定版本的官方归属、固定构建、维护/安全核查边界、许可证和复核时点统一见[存储选型记录](../development/m1/storage.md)；此处沿用当时的核查结果，未再次在线核查或开展完整漏洞审计。弃用接口及签名/继承规则依据为本轮实际读取的Apple已安装SDK，原文副本、相对位置和摘要见`.cache/m1-closeout/official-sdk/sources.json`。此前ready轮实际读取Apple官方[TN3125](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles)、[App Sandbox配置](https://developer.apple.com/documentation/xcode/configuring-the-macos-app-sandbox)与[网络出站entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.network.client)，URL/UTC/原文SHA及JSON保存在`.cache/m1-closeout-ready/isolation/official/`。TN3125明确macOS的App Sandbox启用/配置entitlement属于unrestricted，不依赖provisioning profile；Keychain的restricted entitlement资格不能外推为所有现代隔离的前提。签名验证不等于OS policy生效，实际拒绝证据见下节；该沙箱旅程未新增第三方依赖。

## 决定

接受表中已有证据的参考组合，保持授权、密钥保管、存储、执行隔离和呈现各自替换边界。Host不依赖SQLCipher或Keychain，存储适配器不取得批准权，业务插件没有裸钥、SQL、连接或管理接口。TLS私钥PEM及配置完整性限制继续公开记录，不能随本决定声称所有静态秘密均已保护。

该M1参考组合的授权来源为受信本机stdin与进程内Host，重启和独立恢复后均必须新批准；恢复数据不恢复旧票据或会话。独立高熵根与认证封套已取得原DEK销毁后的真实旧库恢复最小证据，当时尚未实现持久身份／撤销账本和产品恢复后的授权新鲜度对账，后续M2产品实现及当前资格见[进度](../development/progress.md#m2交付单元状态)。合成供钥仅适用独立参考工具，Data Protection Keychain继续作为正式保管候选，成功供钥路径仍待验收。当时App Sandbox只有独立机制实证；当前worker打包集成及完整目标隔离按[worker契约](../contracts/host/worker.md#macos-app-sandbox打包目标)和M3进度核对。已采用参考接口及本轮恢复边界完成RF-03核对；本机第一方范围的M1有限验收见[收尾核对](../development/m1/closeout.md)，不重复Keychain系统写入，也不将保留项记为通过。

## 独立恢复的有限选择与实证

采用成熟AES-256-GCM封装独立随机SQLCipher数据钥，复用根锁已有精确版本的`ring=0.17.14`与`nix=0.31.3`，仅加入独立存储工具及其锁文件，产品workspace依赖保持。工具不增加Provider/注册表或第二份授权/存储实现，解封后的DEK只进入唯一既有Host×SQLCipher旅程；根、外部预期store_id和非零epoch来自数据库之外的受信owner，不让锁定业务数据自证恢复资格。封套及AAD字段由[受限存储契约](../contracts/host/encrypted-storage.md#独立恢复的有限边界)维护。

每个独立随机根仅用于一次封装尝试，失败后销毁、不重试；根/DEK只在所拥有内存和匿名stdin中，磁盘仅存定长认证密文封套，报告仅含静态阶段、非秘密计数/身份和摘要。2026-11-05本轮真实native旅程已验证销毁父owner原DEK后的两次新进程恢复、错误/篡改/交换密钥封套保态拒绝、新Host默认拒绝与明确批准后的新操作及清理，原命令/源码/工具/原生库身份与结果见`.cache/m1-recovery-closeout/storage-initial.{json,log}`及[参考边界](../development/m1/reference-boundary.md#独立恢复的本机有限实证)。

接受的是参考机制与实际接口交界；外部根的保管、当前目标/epoch完整性和新鲜度仍为可信前提。AAD不能证明外部来源可信，也不能检测同epoch数据库快照回滚。根备份/轮换、正式恢复主体、持久撤销与旧授权/会话/备份对账及全部机密落点仍属M2产品门槛；本轮不接入事件服务、KeyOwner、JS或Keychain成功路径，不声称全部库/OS秘密副本已清除。

## App Sandbox的本机有限实证

2026-11-05获准执行一次缓存内native组合，固定同一源码构建无沙箱控制app与只含`com.apple.security.app-sandbox=true`的ad-hoc app；未配置开发者身份/profile，未写Keychain、系统信任或OS策略。`.cache/m1-closeout-ready/isolation/build.json`冻结七条构建/签名检查、输入及产物，`run.json`冻结精确四旅程、真实返回和资源收尾；[进度](../development/progress.md)登记本轮实际状态。严格签名与精确entitlement检查只是前置，以下实际系统行为提供本次policy证据。

| 顺序 | 实际观察 |
| --- | --- |
| 无沙箱控制＋明确传入合成FD | 受控临时文件可读、可打开写及创建；`127.0.0.1`连接成功且listener实际观察，零应用payload；合成FD读写成功 |
| App Sandbox＋明确传入同一FD | 新取得同一外部文件的读/写/创建和直接回环connect均返回EPERM，listener无连接；自身容器合成marker可创建、核对和删除；已传入FD仍可读写 |
| App Sandbox＋不传FD | 外部取得与直接连接继续EPERM；所选FD返回EBADF，自己的容器操作仍可完成 |
| 拒绝后的新进程合法操作 | 新进程再次完成自身容器marker操作及明确传入FD的合法读写；外部取得和直接连接继续被拒绝 |

四个直接进程均在各自三秒预算内退出0、stderr为空、无退出后存活后代；父控制器核对外部合成文件的device/inode/owner/mode/内容保持。正常收尾删除各helper自建容器marker及其目录，OS创建的专用`~/Library/Containers/<随机bundle-id>/Data`容器及metadata可能保留，没有扫描或删除其他用户文件。控制器独占临时目录、监听、授出的FD与进程组，helper只在完整合成marker匹配后使用/关闭该FD。

结果证明这一本机native组合的新资源取得限制和合法操作恢复，也直接证明已开FD是父进程授出的能力：App Sandbox不能代替父进程继承资源治理。没有将隔离装入生产JS worker，没有验证任意进程/IPC/外泄路径、其他目标、整进程RSS配额或完整M3沙箱，不据此开放不可信包或取得完整产品隔离资格。

## 后果与回退

事件服务不接入参考数据库。M2首次产品机密持久化前，须取得Reviewed的独立可信供钥/恢复、全部机密落点、授权新鲜度与恢复撤销对账契约及组合证据；不提供明文过渡。M3开放不可信执行目标前，须取得实际文件/网络/继承资源、预算、撤权/回收证据及适用独立评估；缺失即不开放该目标或信任等级。

存储控制器独占临时文件/进程/管道，适配器独占连接和候选。提交未知或真正清理失败不得复用连接；已确认自动回滚按原错误保态。失去钥、受信目标或授权时拒绝相关操作，仅重新同意/新钥/新启动不证明旧数据已经恢复；独立恢复必须先通过封套认证和原存储校验，再对新操作明确批准。

环境或技术变化时复核受影响契约、源码/产物身份及最小旅程；性能失败保留，不放宽保护或用重跑结果覆盖首次失败。自有版本仍0.1.0；其他机器、低配和安装客户端另行取证。

## M1验收时的验证与保留项

此前ready轮当前生产Release的standard/soak已通过原延迟/资源门槛；本轮独立恢复native及完整原M1检查已通过，检查身份分别为`.cache/m1-recovery-closeout/storage-initial.{json,log}`与`.cache/m1-recovery-closeout/m1-final.{json,log}`，未重新运行浏览器负载。结合受影响接口与RF-03核对，M1在本机第一方参考范围内完成有限验收，具体出口和保留项统一见[收尾核对](../development/m1/closeout.md)与[进度](../development/progress.md)。ADR Accepted本身不代替验收证据；未执行的项目仍待验收，完整产品恢复/隔离、其他平台和发布资格没有由此取得；后续产品实现按所属里程碑出口分别验收。
