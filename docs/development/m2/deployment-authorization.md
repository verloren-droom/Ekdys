# M2：签名部署能力上限与跨启动拒绝

日期：2026-11-06。范围为本机第一方、固定两业务主体、单应用及可选扩展、IPv4回环和受信本地管理。该批对应当时M2的A组（原分组），当前交付单元状态见[进度](../progress.md)；当时把独立签名策略接到实际Host能力授权，不把公开部署上限计作已完成的加密用户同意账本。协议由[会话契约](../../contracts/host/event-sessions.md#签名部署能力上限)和[Host契约](../../contracts/host/plugin-host.md#部署能力上限)维护，取舍见[ADR-0019](../../decisions/0019-signed-deployment-authorization.md)。

## 生产行为与职责

原Bootstrap新增必填authorization，将精确包ID/摘要绑定允许申请的cap。Package复用准入时计算的摘要，manifest的scope/purpose/required及实际JS全部参与绑定，不重复读取/计算或保留原manifest副本。缺条目拒绝全部；同ID错误产物或未声明cap明确报错。没有旧payload兼容或默认全允许。

签名部署上限允许申请，原本次明确yes才能建立grant。Host唯一拥有当前上限、grant、代次和最终验票；批量收紧先全量预检再一次分配代次修改全部变化项，不变幂等。Engine在批准前接入签名政策，缺必需能力保持禁用，不执行应用初始化；TLS与受信管理仍可运行。原运行期批准/解锁/启用不能越过政策，也不能使旧票据复活。

发布/恢复复用原检查点事务并同时核对凭据/政策只收紧；apply authorization沿同一root、路径、独立摘要和ready检查点验证管理员/主体后，把政策owner移交原actor。Engine核验原Package，收紧同一Host；禁应用清state/view、取消扩展和队列，禁扩展保留应用，原inflight继续独占回收。apply credentials只负责Sessions，两条命令不提供跨owner原子性。

Python签发方在内存保留本次所需同意数量，来自独立准备的政策与精确包交集；服务复用时不从待读配置学习期待/同意，不多发yes。所有路径仍由入口提供，没有开发机绝对路径、新依赖、常驻线程、轮询或新钥/nonce owner，内部版本保持0.1.0。

## 实际验证

本轮从前轮300份最终源码/固定产物零漂移开始，基线清单SHA-256为`d33643b2f5053cc9062bb7a09e3e2974ed392ea00f4c0b3cafe87087bff4dcce`。前后源码、差异、原始命令/日志及产物身份归档于`.cache/m2-authorization-policy/`。保持原固定Rust工具链、locked/offline、两build jobs，root串行执行；所有网络仅合成测试输入和127.0.0.1，正常验证TLS，不修改系统信任或Keychain。

新增15条Rust功能及2条Python旅程，复用既有发布/恢复/主体测试；实际覆盖正常批准/真实执行→单向发布→在线收紧/运行期重新批准拒绝→在途旧结果不提交→同文件新启动仍拒绝→明确新合法操作及原owner收尾。还检查缺失/重复/未知schema、错包/范围变更、扩权拒绝双文件保态、双目标预检失败与代次耗尽不半改及幂等。保留独立密码学向量；旧缺authorization配置仅作拒绝/原密码学证据，不保留旧加载代码。

完整原计划98.088秒退出0：343Rust功能＋1doc、56SDK/Web、117Python（54.531秒），包含21真实Rust网络及29startup；格式、严格all-targets Clippy、类型/debug构建、空宿主及四CLI通过。90Markdown通过，6忽略/0过滤，309份源码/固定产物执行前后零漂移；最终只Markdown收口并另检。真实TLS新旅程首进程4次连接、重启6次，保持原8/s；在线accepted4、重启初始0后新操作2，原双会话与同伴保持。

首轮沙箱内完整检查25.516秒失败，134项event库通过、21真实网络在合成证书准备或回环socket创建失败，两项socket明确EPERM；未进入其对应网络验收。保留原日志SHA-256 `44f9a8fc06988548ce9ec28d50dcdf613baa0592d52922bb0dabd95b5a3d9465`后按原源码和门槛获准沙箱外完整通过，通过日志SHA-256 `1a606e27483ad1f089b4651935d3acbadbb7624fa21aa5d3130c4f6d38808723`。OpenSSL证书准备底层原因未单独证明；历史11项startup一秒worker超时本轮未复现，仍保留观察，不由新通过关闭。

新schema独立向量实际用本机OpenSSL4.1.0生成，使用RFC8032公开测试种子（仅stdin）、同一用途域及精确payload；独立hash为`6123e7d86c6cb9516e30b7fa88e9a505d9b611a39a5e563326d06a3a35966312`，输入/输出归档`openssl-vector.json`。旧向量仍验证原精确签名/摘要，但旧无authorization正文在完整loader明确拒绝。未添加旧生产解析或恢复兼容。

Host、Package、Engine 和 actor 有 7 项流程验证，政策、Bootstrap 和发布另有 7 项，另以 2 项 Python 测试及真实 TLS 流程验证相关调用。根另加1条管理路由旅程。审查修正optionalcap初始启用条件并删除多余分支，明确预检不证明包绑定、actor排队后timeout不能证明未应用。本增量按本机第一方范围受限Reviewed，同任务交叉复核不是独立安全审计。

debug事件程序SHA-256为`a84a87eecfd1f2590d1ccb98b948d4d5e6e15fc051acfd30884f05db4e7ceeba`，宿主为`9bbded634ea3a87b7eedec074e480eac17693e5bcb7dbbfb94508099ce94be26`。当前源码/产物、每次检查身份及最终差异见`validation.json`；本轮未重建Release或执行GUI浏览器/性能/原生存储。

## 范围与下一步

部署政策只保存公开产物标识和能力上限，不含个人信息、用户同意/撤销历史、审计或秘密。runtime revoke/lock仍只在进程内；完整账户、加密的持久同意/撤销与审计、独立期待/根保管、产品存储/钥生命周期和任务组合继续推进。所需加密owner和当前权威应连同恢复一起实现，不能通过公开政策绕过机密持久化要求。

文件同步、检查点与外部期待仍受原本机边界约束，不取得全局最新、整套回退抵抗、同euid/ACL/祖先隔离、全部I/O失败/断电/NAS或低配长期资格。Apple成功供钥/签名和其他设备列为待验。未运行的Release/浏览器/性能不得从旧14.5ms或本轮功能通过外推。
