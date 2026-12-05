# M2 单一配置管理员的启动认证

日期：2026-11-06；M2仍在“主体与授权”。本轮以已归档前轮272份精确最终源码为对照；初次工作树核对时，已授权的status调用方两处修复已开始，因此不声称全部修改前工作树零漂移。原始对照及目的先记录于`.cache/m2-control-auth/baseline.json`和`METHOD.md`。

先修复真实浏览器管理工具遗漏`authorization_locked`的旧形状期望，继续严格检查完整三字段状态。原完整基础回归不跑浏览器，这个调用方错误会让正常浏览器管理旅程提前失败；本轮补定向红绿和实际当前可执行程序组合验证，不放宽服务或工具字段。

主实现为已签配置中的独立管理员ID/管理公钥、每启动新随机挑战，以及进入包/同意/worker/listener前的一次私钥证明。原逐项yes、Host权限与最终复核保持。协议、预算、错误、状态及全部信任限制单一维护在[会话契约](../../contracts/host/event-sessions.md#单一配置管理员的启动认证)，取舍见[ADR-0016](../../decisions/0016-control-authentication.md)。删除旧仅subjects payload、旧公开构造及签名输入错误别名，不增加兼容分支。

## 实现与验证

`BootstrapConfiguration`先认证外部根/原payload，再验证administrator+subjects，一次into_parts转移业务凭据与控制身份。ControlIdentity→ControlChallenge持公开绑定/原摘要/新nonce，verify消费成功或失败；app只组装输入输出和顺序。私有encoding共享hex、ID语法和公开SignatureProof，生产依赖credentials→control_auth→encoding，无反向循环；Config/Sessions/Engine不持管理私钥或第二份管理状态。两signer共用受限借fd输入，预算分别32+1024和32+512；不新增trait/provider、第三方包版本或线程，自有0.1.0保持。

完整原检查计划`python3 -m scripts.checks.workspace`100.502秒退出0：300项Rust功能＋1doc、56项SDK/Web、108项Python，含21项Rust真实回环网络及CLI/TLS/WSS/PTY旅程。格式、严格Clippy、类型/debug构建、空宿主、四CLI和81篇Markdown通过；5原忽略＋1常规成本忽略、0过滤。相较前轮新增9项Rust/5项Python已含总数，不重复累加。全检前后279份源码零漂移；后续只整理Markdown再检。

真实CLI旅程读取当前进程的挑战并核对合成管理员/原配置摘要，再用独立管理key签名；错误key、篡改摘要、旧proof跨启动重放、旧yes绕过和坏proof均在同意/worker前拒绝。空EOF结束，截断/坏UTF8/超限沿原静态输入错误；新挑战/正确proof后仍四项新同意。sign-control精确512请求/超一writer仍开即拒绝、schema/尾随/UTF8、断stdout、普通文件未读即拒绝及pipe恢复；同一测试owner保留原输出并共享截止，明确回收直接child及capture endpoints。随机源失败、底层read/EINTR及控制成功确认写入时刻的故障未独立注入，不声称这些动态资格。

采用公开合成seed，由独立OpenSSL4.1.0经匿名继承fd生成新bootstrap与control固定向量，测试核对实际消息字节与签名，不只自签自验。原算法/API仍为[RFC8032](https://www.rfc-editor.org/rfc/rfc8032)及[ring上游](https://github.com/briansmith/ring)，上轮官方副本/摘要仍在`.cache/m2-bootstrap/official`；本轮没有新密码算法或依赖选型，不声称重查当前最新发布。当前两个向量及公开原消息保存在`.cache/m2-control-auth/openssl-vectors.json`及对应message文件，未写随机种子或秘密文件。

Python供给/握手只对本次自建服务，严格匹配管理员/原payload摘要/nonce编码及signer公钥，收到精确control_authenticated才发原yes。管理员seed只在构造局部借用，不挂ServerProcess；CPython/ring/OS副本仍不保证全部清零。测试覆盖8类坏challenge/错signer/坏ack拒绝、未对错误挑战签名、清理后新child恢复；共享root拒绝发生写文件前，原配置保持。每次signer有独立5秒业务预算，握手方法也有自身检查；内部signer不借外层余量，不能称整个握手绝对5秒硬期限。

## 真实浏览器管理与评审

当前debug服务端加既有debug worker，Zen1.24b两个临时隔离上下文50.217秒退出0（报告内业务49.830秒），acceptInsecureCerts关闭。错误CA/主机名/过期证书均拒绝，认证/连接恢复、双方轮流撤会话后旧Cookie实际401、另一端保留草稿继续、显式重登续号新操作通过。应用及扩展三项能力分别拒绝/重批仍不启用或执行，显式start后只处理新操作；状态只读与正常停机均通过。常规页面33条、管理旅程6+16条及6次扩展回复按原报告各自口径保留，不合并为业务容量；smoke负载计划4条全部开始/接受/内存接受/对端观察，未知/拒绝0。smoke不适用性能门槛，不把4条分位数或重叠基础检查时的资源采样当standard/soak、Release或低配资格。原报告`.cache/m2-control-auth/browser-management-current.log`保留完整数据。

管理工具原实现两项定向实际先在旧status期望处失败，修复后2项通过，结果摘要`.cache/m2-control-auth/precheck-status.json`明确不是完整原始日志；未删除新字段或放宽比较。纯Python定向8项和18项通过，全部已含完整108项。本轮full/browser均一次通过，无新的未解决动态失败。

复核覆盖核心编码、向量、实际 CLI 调用、工具状态和资源清理。受影响配置、启动控制与工具增量受限Reviewed，同任务协作不是独立安全审计。方法、差异、精确源码/产物、命令与原日志统一于`.cache/m2-control-auth/validation.json`，不把上轮Release或性能报告转移到本轮。

管理员只针对原受信本地控制通道，不开放远程管理或插件能力。持久批准/撤销、独立最新策略、防配置回滚、完整账户/MFA、根保管及产品数据保护仍未完成。CLI不设认证读取硬期限；工具期限、源码/产物和平台资格分别记录。长寿命Browser/ServerProcess在Popen构造中受中断的接管窗口目前仅源码推导，未动态复现，本轮不以正常收尾测试声称解决；后续需沿既有不同生命周期闭合该短接管窗口。

后续[当前配置核对](configuration-pin.md)在管理员挑战前强制独立预期摘要，拒绝同根旧配置；本记录中“防配置回滚未完成”描述的是当时实现。独立期待保管和持久授权依然未完成，旧回归和浏览器报告保留原源码身份。
