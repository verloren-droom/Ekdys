# M2：签名配置中的跨启动凭据撤销

日期：2026-11-06；当前仍在主体与授权。本轮从281份上轮最终源码和固定构建产物逐项SHA-256零漂移起步，原始对照和目的在`.cache/m2-credential-revocation/baseline.json`及METHOD.md；先契约后实现。

本轮落实保留稳定ID但没有可用引导凭据的签名配置状态。credentialHash必填，严格字符串或显式null；私有非Option DTO区分缺失和null，转换到BootstrapCredentials既有Option，不新增disabled开关、重复认证表或保留废弃校验值。重复ID始终拒绝，仅存在的两个可用校验值相同时拒绝，两个null合法；管理员独立。顺序、错误和信任限制见[契约](../../contracts/host/event-sessions.md#签名配置中的跨启动凭据撤销)，取舍见[ADR-0018](../../decisions/0018-configured-credential-revocation.md)。

## 实际验证

三组核心旅程覆盖A正常→B显式null/正确当前期待→B两次独立加载、同伴可用、撤销管理目标和管理员证明保持→C明确新校验值恢复；旧可用配置在B期待下拒绝，B不再含旧校验值。另验证两主体均null仍可管理认证、只恢复一方时另一方保持拒绝；缺字段、各错误类型、字符串null、重复字段/ID/实际hash和未知disabled字段均明确拒绝，当前owner保态后合法凭据配置可恢复。原字符串状态与独立OpenSSL向量继续合法。测试分离到私有子模块，没有新增公开测试入口。

两组真实CLI旅程使用正式签名模式，分别签发一方/全部撤销配置。旧文件配新期待、新文件配旧期待均在预检及正常入口返回mismatch，stdout空、worker未启动、文件不改；正确凭据配置预检成功，两次独立启动仍需不同随机挑战、管理员proof和原四项同意。该启动夹具止于预定exit7 worker，不当作网络就绪或任意进程树资格。坏schema还经测试专用外部签名加匹配期待送入真实启动，确认拒绝来自schema而非签名或摘要，纠正后新启动恢复。

真实Python TLS/WSS旅程使用当前debug服务/worker、正常CA/hostname/TLS1.3验证、仅127.0.0.1：A正常双端操作→运行期撤销Alice且Bob继续→停机→同根B新管理员、Alice显式null、主体重排，独立pinB拒绝旧A→B新证明/原同意，Alice原令牌及旧Cookie401，Bob稳定身份继续→完全相同B、pin与管理员再次新进程加载，**不重写或替换原文件**，inode、mtime_ns及字节均不变；Alice仍拒绝，Bob新会话/请求号从零及新操作通过→签发C明确新随机凭据、独立pinC拒绝旧B，所有已知旧Cookie/旧Alice令牌拒绝，双端新操作恢复。四阶段accepted分别6/1/1/2，保持原8/s限流和两次正常窗口等待，没有放宽或自动重试；各server正常退出0、reader终止、PIPE和进程组回收。该旅程验证重启读取，不声称断电/文件系统崩溃耐久。

原完整`scripts/checks/workspace.py`首次89.641秒退出0；跨职责审查提出更强取证后，仅修改测试使B第二次不重写文件并核对inode/mtime/字节，最终原完整计划**80.485秒退出0：307Rust功能＋1doc、56SDK/Web、109Python**，含21真实Rust回环网络与CLI/TLS/WSS/PTY。格式、严格all-targets Clippy、类型/debug构建、空宿主、四CLI探针和85Markdown通过，5原忽略＋1成本常规忽略、0过滤。净增5Rust功能，原Python主体旅程直接扩展；两次检查全部通过，不把耗时差当性能收益。最终代码检查前后零漂移，最终仅Markdown收口并独立检查。

## 职责、评审与剩余边界

核对统一解析入口及 Rust 资源所有权。真实 CLI、TLS 及保留原文件的测试验证了相应边界。受影响增量在本机第一方范围受限Reviewed，同任务协作不等于独立安全审计。

生产代码仅变更credentials解析，Config→Sessions仍move唯一认证/撤销状态，Engine仅持ID；管理员、Host开始/最终授权、传输加密及资源owner保持。没有新依赖、版本、线程、钥保管、nonce生命周期或生产持久writer，自有0.1.0保持。精确源码/前后归档、差异、全部命令/原日志和产物见`.cache/m2-credential-revocation/validation.json`。当前debug event SHA-256为`b92b5bb372bb9bff56b6320469a572af7230d6b2552643a7d9f76851290ef7c8`；本轮未重建Release、运行浏览器/性能或原生存储，不转移旧报告身份。

此策略不把运行期revoke命令变为持久写。外部签发方仍独立发布配置和期待；修改文件不热撤权旧实例，恢复须明确新随机凭据，但系统不保存历史集合以证明从未重用。发布崩溃提交、独立checkpoint保管、全局新鲜度、完整账户/持久批准及产品存储/钥生命周期继续开放。Keychain签名资格和其他机器列为待验；长寿命Popen中断接管窗口仍是未动态验证的静态发现，本轮正常收尾不关闭它。
