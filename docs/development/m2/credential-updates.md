# M2：运行中的签名凭据策略

日期：2026-11-06。M2主线仍在主体与授权。本轮把已有签名撤销配置接入运行中的事件服务，外部发布方独立提供新payload摘要，经已认证的原受信stdin显式应用；仅允许当前两主体凭据收紧。契约由[会话契约](../../contracts/host/event-sessions.md#签名凭据策略的在线应用)单点维护，决定补入[ADR-0018](../../decisions/0018-configured-credential-revocation.md)。

## 实现与所有权

ControlChallenge验证成功后转移原ControlIdentity给管理流程，失败仍消费挑战；没有复制管理员owner或保留nonce。原BootstrapTrust在新期待下复用启动原签名根；复用同一有界私有文件适配、验签、摘要核对和严格schema。新配置必须保持已认证管理员的ID/公钥。文件读取和密码校验在会话锁外，候选按稳定ID映射、先完整检查，再在唯一原Sessions锁内清理verifier及session、发布原close；不重排业务槽位，也不替换同伴的活动会话。原Lease独占连接释放，Engine保持ID及请求号权威，Host开始/最终授权不变。

当前null不能恢复为任何hash，当前非空只能保持同值或变为null；该规则包括原运行期revoke产生的撤销。更换主体、管理员或令牌整批拒绝，不能留下先撤销一项后第二项失败的部分结果。重复合法策略幂等。没有第二份认证表、actor邮箱、生产文件writer、钥/nonce、依赖、版本或线程；自有版本保持0.1.0。

## 验证与证据

285份上轮最终源码和固定产物SHA-256零漂移，基线摘要`f5a6d1e3e5bd89ff46a327b5b27523ee814a61661dd6c372910b26ddebe42041`。本轮源码前后、差异、每次检查命令/日志和产物身份保存在`.cache/m2-credential-updates/`，完整结果汇总见`.cache/m2-credential-updates/validation.json`。

新增4项Rust完整旅程：同管理员不同摘要、原信任根保持、坏期待及管理员ID/公钥变动后合法纠正；主体两种初始顺序、重排不换槽、候选后项非法整批保态、同伴session/期限/active登记保持、两null/幂等、原runtime撤销不能恢复及poison拒绝；计算中应用策略后Engine最终以session_closed拒绝候选，业务状态/修订保持、消费已观察请求号且peer新操作继续。纯会话规则放在私有rules_tests子模块，合成active不当作真实连接/Lease证据。既有管理旅程补入新命令，确认绕过满actor邮箱且原队列保留；监督旅程在管理后注入原四类后台故障，确认原join及错误优先级保持。

新增Python真实TLS/WSS旅程复用唯一ServerProcess/reader：两主体正常操作→坏摘要/签名、缺文件、0644和最终symlink明确拒绝→首项拟撤销Alice、次项换Bob的hash/ID或管理员时整批拒绝，双方原连接继续→同root/admin、主体乱序且Alice null的策略成功，Alice传输真实EOF/reset且旧Cookie/令牌401，Bob原WSS/请求号继续→重复幂等→原活动策略配正确旧摘要也拒绝、Alice再次401→原runtime撤销Bob后activeBob策略拒绝→显式双null可应用、管理继续→停机正常退出0并回收reader/管道/组→旧启动期待拒绝当前文件→同双null/独立新期待重启不改原文件，inode/mtime_ns/字节保持，两端原Cookie/令牌拒绝、管理正常。accepted在线阶段精确7、重启为0。原实例总8次接入、新实例4次，原8/s及I/O期限保持，无自动重试；EOF/reset不声称WS Close握手或服务线程join。测试发布方只做私有原子replace，不声称fsync耐久。

原完整`scripts/checks/workspace.py`一次**86.036秒退出0：311Rust功能＋1doc、56SDK/Web、110Python**，含21项真实Rust回环网络及CLI/TLS/WSS/PTY；格式、严格all-targets Clippy、类型/debug构建、空宿主、四CLI和86Markdown通过，5原忽略＋1成本常规忽略、0过滤。代码及288份源/固定产物在检查前后零漂移；检查后仅Markdown收口并另检，没有本轮动态失败。当前debug事件产物SHA-256为`90b295517179c9eed713eb89ad95f77d863bf37ede631f3d0c09bea4a3feaacb`，空宿主debug保持原身份；Release/浏览器/性能/原生存储未重跑。

核对核心、Python 及 TLS/WSS 流程后，修正评审范围、启动与在线状态的预期，以及同步文件 I/O 的限制说明。增量在本机第一方范围受限Reviewed，同任务协作不是独立安全审计。导航补齐既有ADR-0017/0018，当前进度覆盖有效快照，未引入旧格式或兼容分支。

## 未闭合的边界

外部发布方负责文件原子替换/耐久和独立当前期待的持久保管。服务只应用本次核验的快照；成功不证明磁盘仍相同、已fsync或连接已join。下次启动仍需独立新摘要、管理员新proof和Host同意；同时回退文件/期待/程序仍不能证明全局最新。原运行期revoke不自动持久化，运行期撤销/批准的持久提交、独立checkpoint、提交未知及崩溃对账继续开放。

在线读取同步且无文件系统硬期限，阻塞时控制线程不能处理quit或观察owner退出；读取适配仅有字节/类型边界，当前本机受信配置范围不外推NAS文件系统故障资格。

本轮仅本机合成数据与IPv4回环。Keychain成功供钥/签名资格、其他机器列为待验；产品存储/密钥生命周期、M3生产worker隔离、M4安装端及业务插件按路线另验。Release性能、浏览器和原生存储结果保持各自源码/产物身份。
