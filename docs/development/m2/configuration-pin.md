# M2：当前启动配置核对

日期：2026-11-06；本文件记录当时M2启动配置核对的实现与验证，当前状态见[进度](../progress.md)。该批以上一批279份最终源码逐项SHA-256零漂移为基线，先更新契约与取舍，再实现和验证；原始对照与方法在`.cache/m2-configuration-pin/baseline.json`及`METHOD.md`。

同一签发根的有效旧配置可能恢复旧管理员和旧业务凭据；随机新挑战只拒绝旧证明，无法拒绝旧管理员再次签名。正常启动及预检现在强制独立输入当前原payload SHA-256：唯一BootstrapTrust持可信根和期待值，验签后计算一次摘要，匹配后才解析并转移身份；同一摘要继续用于管理员挑战。格式、顺序和错误由[会话契约](../../contracts/host/event-sessions.md#启动配置来源认证)维护，取舍见[ADR-0017](../../decisions/0017-current-configuration.md)。

删除旧BootstrapKey及仅公钥加载入口，全部CLI、测试和工具采用同一必需参数，无默认值、环境回退或旧布局兼容。Python只在明确生成该次payload时建立预期值，原ControlCredentials.configuration_hash同时用于argv和挑战核对；不从待读文件重算可信值。业务凭据仍由Config→Sessions唯一拥有，Engine仅持不可变ID/请求号；不序列化或恢复Host票据、Instant期限、会话或批准。签名器只做schema/角色校验后签名，删除其无用摘要计算。

## 实际验证

核心旅程以同一根签发A/B，B更换管理公钥及一方凭据；固定B期待时，旧A及重排其外层JSON仍拒绝。正确B只接受新凭据，旧管理私钥无法认证B，新私钥/新挑战后恢复，原owner撤销状态不受失败加载影响。原payload空白/转义变化必须匹配新摘要，外层等价JSON保持可用；独立Python hashlib固定向量核对SHA-256，原独立OpenSSL Ed25519向量保持。

真实CLI分别验证预检与正常入口的错摘要、六类编码/长度错误、旧参数形状及同根旧配置拒绝，要求stdout空、无worker标记、文件原字节不改。明确安装B并更新期待后，预检成功，正常启动仍需新管理员证明和四项同意；该启动夹具止于预定exit7 worker，不能称为服务就绪或任意进程树资格。

真实TLS/WSS旅程使用新debug服务和现有debug worker、正常CA/hostname/TLS1.3验证、仅127.0.0.1：A双端操作→撤销Alice凭据并验证同伴继续→正常停机→独立期待为B但回放旧A，精确mismatch且进程/PIPE/组回收、文件保持→B新管理员认证/四项同意→旧Cookie及旧Alice令牌401→新Alice令牌与Bob稳定身份双向新操作恢复→正常停机、reader及进程组回收。B也调整主体顺序，请求号明确在新进程从零开始，不声称持久去重。

首轮完整回归82.316秒退出1：Rust及SDK已通过，但新增Python夹具全局拦截Popen，误拦截Darwin清理中的ps并在argv断言失败。定位后，测试工具仅拦截精确匹配的 SERVER 调用，其他进程原样委托；未改生产cleanup、预算或错误。真实主体定向1项1.791秒退出0；最终原完整`scripts/checks/workspace.py`计划84.997秒退出0：**302Rust功能＋1doc、56SDK/Web、109Python**，含21真实Rust网络及CLI/TLS/WSS/PTY。格式、严格all-targets Clippy、类型/debug构建、空宿主、四CLI探针及83Markdown通过；5原忽略＋1成本常规忽略、0过滤。首轮原始失败日志、定向和最终报告分别保留，不称旧生产代码红绿。27项Python定向只有观察摘要，已标注不是完整原始日志，也不作为夹具修复后的真实证据。

## 评审、身份与剩余边界

核对核心库、文件流程、供给与 TLS 测试，并以实际 CLI 验证迁移及生产顺序。受影响增量在本机第一方有限范围Reviewed，同任务协作不等于独立安全审计。没有新算法、包版本、依赖边、线程、持久文件或自有版本变化（仍0.1.0）；现有授权/加密/取消和资源owner继续保持。最终代码与完整检查逐字节一致，最终Markdown单独复核。

精确源码/前后归档、差异、命令、原始日志和产物见`.cache/m2-configuration-pin/validation.json`。当前debug event SHA-256为`294f89f883c583e1298007744541ef635ed7775b2892aee5a72bab63a778a9ec`。本轮未重建Release、运行浏览器、standard/soak或原生存储套件，不迁移旧性能、SQLCipher或双Web报告身份。

此能力只核对独立受信启动方指定的当前内容。如果配置和独立期待来源/argv/二进制同时回退，仍无法证明全局最新；运行中改变外部期待不热撤销现有进程。已有revoke命令仍是进程内状态，持久批准/撤销提交、受保护记录、独立checkpoint保管与崩溃对账、完整账户及产品存储/密钥生命周期未完成。长寿命Browser/ServerProcess的Popen中断接管窗口仍是未动态验证的静态发现，本轮正常收尾不关闭它。Apple签名/Keychain及其他机器列为待验，不要求立即介入。

后续[签名凭据撤销](credential-revocation.md)新增显式null的当前策略，保留ID且在重复加载时拒绝原凭据；本轮配置核对及全部报告保留原身份，动态持久提交仍未完成。
