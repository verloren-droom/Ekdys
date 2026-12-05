# M1 macOS 原生供钥参考契约

- 版本：1；状态：Draft，供RF-01/02的现代平台供钥候选实现与取证；不是正式密钥服务。
- 提供方：独立`tools/keychain-check/main.swift`；调用方：受信本机控制器，取得密钥数据后通过匿名管道组合[SQLCipher参考适配](encrypted-storage.md)。插件、JS、网络入口不获得供钥接口。
- 关联R-15/R-16/R-21、O-08/O-09及[参考信任边界](../../development/m1/reference-boundary.md)。

## 信任主体与选择

候选仅面向macOS已登录用户上下文，使用系统Security的SecItem API及Data Protection Keychain。显式设置`kSecUseDataProtectionKeychain=true`、不进行iCloud同步，新条目使用`WhenUnlockedThisDeviceOnly`；不使用已弃用的文件Keychain、`SecKeychainCreate/Lock/Unlock`或明文备用文件。无UI访问使用`LAContext.interactionNotAllowed=true`，不使用已弃用的UIFail常量。

系统按调用方代码签名、访问组、授权profile与当前登录/解锁上下文决定操作资格。随机条目标识只是路由，不能自证调用者身份；查无条目也不能证明有创建资格。签名/profile、运行上下文或认证不满足时明确拒绝，不添加伪造entitlement、不修改默认钥匙串或锁定用户会话。该候选不覆盖Linux/NAS及无登录上下文的daemon。

## 有界协议与所有权

helper仅接受`provision|fetch|remove ACCOUNT`。ACCOUNT为控制器新生成的32位小写hex公开路由标识，固定service为`dev.ekdys.key-source-check`；它与受保护的存储目标、密钥内容不同，不作为授权依据。

| 操作 | 输入与结果 | 系统行为 |
| --- | --- | --- |
| provision | pipe stdin恰48B后EOF：32B随机钥＋16B预期存储目标；成功输出静态JSON | exclusive Add，已有项明确duplicate，不更新或覆盖 |
| fetch | stdin必须EOF；pipe stdout成功仅48B二进制密钥数据 | 精确class/service/account、非同步查询，核对返回保护类和密钥数据长度；无条目拒绝 |
| remove | stdin必须EOF；成功输出静态JSON | 仅删除精确本轮条目，缺失明确报错，不做整组删除 |

参数和输入预算在SecItem前校验。超预算不等待额外输入或EOF；fetch在调用系统前拒绝普通文件或终端stdout，provision拒绝普通文件stdin。fstat只能确认pipe/FIFO，匿名性及收件方由受信控制器创建的PIPE保证。helper无常驻缓存；钥、目标及其hex不进argv、环境、文件、诊断或报告。Swift/Foundation及系统内部副本不能承诺全部清零。

控制器唯一拥有合成测试输入、临时数据库、helper和存储子进程及管道。每次取钥必须来自新的helper进程，原RAM密钥数据仅用于本轮一致性/泄露扫描，不作为取钥失败后的备用供给；获取失败时不启动依赖该密钥数据的存储操作、不初始化替代库。Host存储权限仍独立批准，系统成功取钥不等于插件有读写权。

## 失败、清理与恢复边界

错误为静态分类，包括missing、duplicate、signing_required、interaction_required、authentication_failed、unavailable、invalid_configuration/material及输入/输出故障。输出失败、超时或退出未知不能证明已完成的Add/Delete未生效，不自动重试或伪报回滚；控制器核对精确条目并显式清理。duplicate不取得该条目的清理所有权。清理失败独立可见，不能因进程退出0或数据库验证通过就报告全部回收。

删除条目只阻止后续取钥，不能收回已加载到SQLCipher连接的钥或已交付明文；当前Host撤权继续由票据检查执行。该密钥数据不保存旧批准、会话或CallTicket，也不作为持久授权/撤销新鲜度来源。

`ThisDeviceOnly`不迁移到另一设备；缺失不得自动生成新钥覆盖旧数据库。真实失钥恢复要求预先选定独立恢复主体及受保护的恢复凭据与封套，本切片不实现。测试父进程重新导入旧RAM钥不算失钥恢复。OS锁屏、重启、账号切换、生产签名与跨机器资格分别取证，不通过旧API或模拟结果补齐。

## 业务旅程与评审

必须区分协议回归、系统运行资格和真实数据库组合：

1. 坏参数、短/超量密钥数据、尾随输入和输出落普通文件在系统调用前拒绝，进程/管道回收。
2. 明确provision→helper退出→新进程fetch→真实SQLCipher正常打开及Host未批拒绝/新批准→新写读取。
3. 同条目的不同密钥数据重复provision拒绝，重新fetch仍为原密钥数据；错误条目查询/删除不能改变原条目。
4. 精确remove→新进程fetch缺失拒绝→数据库文件集合不变，不启动存储或从缓存补钥。
5. 权限/运行资格不足明确标为该候选受阻，后续成功路径保持未执行，不将拒绝或编译成功写成供钥已通过。

实际官方来源、命令、源码/产物身份、运行结果、评审及未覆盖项只在[原生供钥记录](../../development/m1/key-source.md)和[进度](../../development/progress.md)登记。本候选与单次组合均不关闭正式恢复、持久授权、完整隔离或M1整体出口。
