# M1 原生供钥候选与运行资格

更新：2026-11-05。本轮实现现代macOS原生供钥helper及平台无关的有界管道控制器，实际系统创建返回`keychain_signing_required`。Apple 签名和配置描述文件待验收，平台无关核心可独立推进；后续成功供钥、删除及SQLCipher组合未执行，不计为通过。契约见[原生供钥参考](../../contracts/host/key-source.md)，实际状态统一见[进度](../progress.md)。

## 官方依据与取舍

本轮实时读取6份Apple官方资料，均HTTP200；URL、抓取UTC、原始JSON、正文、响应元数据与SHA-256保存在`.cache/keychain-source/official/sources.json`，本机Apple SDK头文件身份保存在同目录`sdk-sources.json`。没有以第三方文章替代官方依据：

- [TN3137：macOS Keychain API与实现](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains)推荐SecItem及Data Protection实现。每用户只有一个现代Keychain，只适用于用户登录上下文；临时文件Keychain不等价，也不适用于无登录上下文daemon。访问组依赖签名entitlement及授权profile，CLI须具备适用的app-like bundle配置。
- [Data Protection选择](https://developer.apple.com/documentation/security/ksecusedataprotectionkeychain)须每次显式true，macOS默认SecItem仍可能选择旧文件实现；不通过开启iCloud同步替代。
- [WhenUnlockedThisDeviceOnly](https://developer.apple.com/documentation/security/ksecattraccessiblewhenunlockedthisdeviceonly)仅解锁期间可访问、不跨设备迁移，不能充当失钥恢复方案。
- [访问组](https://developer.apple.com/documentation/security/sharing-access-to-keychain-items-among-a-collection-of-apps)说明：无权查询可能表现为ItemNotFound，查无条目不证明可创建；添加时资格不足返回[MissingEntitlement](https://developer.apple.com/documentation/security/errsecmissingentitlement)。
- [LAContext.interactionNotAllowed](https://developer.apple.com/documentation/localauthentication/lacontext/interactionnotallowed)提供无交互控制；本机当前SDK已弃用旧UIFail常量和SecKeychain Create/Lock/Unlock等接口，不为测试方便引入旧路线。

该候选限本机macOS登录用户，不能推导Linux/NAS供钥。系统签名身份与Host插件批准也分开：取到钥不授予StorageRead/Write，删除钥匙串条目不收回已加载到连接的钥或已交付明文。正式恢复主体、持久授权与当前撤销来源仍需独立选择及验证。

## 实现与资源所有权

`tools/keychain-check/main.swift`仅使用系统Security/LocalAuthentication/Foundation，无新增第三方包。provision独占创建、fetch跨进程取得、remove精确删除；固定service、随机公开account，48B受保护密钥数据为32B随机钥及16B预期目标。禁止UI及同步，fetch还核验返回保护类，弱类或缺失属性拒绝。秘密仅走RAM/stdin/匿名stdout，普通文件/终端输出在系统访问前拒绝；无默认Keychain回退或明文备用文件。

`scripts/checks/key_source.py`只拥有受信子进程、缓冲、临时数据库及本轮精确条目的清理。它复用`scripts.checks.sqlcipher.prepare_storage`的同一原生构建和产物身份，不复制SQLCipher构建流程。输出字节、退出期限、直接child及完整进程组/管道均有限；所有权移交只在成功退出和清理之后。错误返回、超量、迟退出和清理失败不交付密钥数据。报告若检出raw/hex秘密，丢弃整个原报告后只保留静态失败，不能把被判不安全的报告再打印。

duplicate不取得清理所有权；输出故障或超时后的系统操作可能已经生效，控制器保留unknown并按精确account尝试清理。进程取消并非系统Keychain事务取消，即使清理观察到missing也不能冒充已确认未曾创建。本轮实际结果是明确的签名拒绝，未进入该未知分支。

## 实际结果与后续验收

严格Swift编译（`-O -warnings-as-errors`）通过；保留链接器环境中的`search path '/lib' not found`告警，不写成完全无告警。精确源码、产物及构建日志见`.cache/keychain-source/swift-build-policy.json`。10次真实helper调用覆盖坏参数、短输入、超量且不发EOF、尾随输入、普通文件stdin/stdout拒绝且0B文件；均在SecItem前结束，进程、管道及临时文件全部回收，见`protocol/result.json`，这不是原生供钥资格。

真实系统组合按具体工具批准执行：沙箱内随机缺失条目只读查询返回系统不可用，同查询在获准沙箱外返回missing；随后实际provision返回`keychain_signing_required`，主控制器退出1、`passed=false`、`qualification=blocked`，临时目录已删除，未创建本轮条目。codesign只读元数据显示当前helper为linker临时签名、没有Team身份。该结果是系统资格不足，不是审批拒绝或数据库失败；保留原报告`.cache/keychain-source/key-source.log`，不重复尝试、不切换旧API。

平台无关控制器新增6项实际子进程故障/恢复回归：截断/超量/非法终态、完整密钥数据但迟退出、实际清理后注入失败、预期缺失却意外取到密钥数据、报告泄露丢弃和晚失败不保留passed。它们不访问系统Keychain，也不代替成功Add→新进程fetch→真实数据库→精确remove→missing及数据库保态旅程。整体检查、源码/差异与产物身份见`.cache/keychain-source/validation.json`。

后续只有在操作者提供适用签名/profile及登录上下文时，才使用该精确签名helper继续上述组合。控制器显式接收路径，不硬编码安装位置，不替用户创建身份或修改系统信任。正式失钥恢复、锁屏/重启/账号切换、跨设备以及无登录服务端供钥继续开放；当前候选暂缓不阻塞其余平台无关核心。

```sh
xcrun swiftc -O -warnings-as-errors -module-cache-path MODULE_CACHE \
  -o HELPER tools/keychain-check/main.swift
python3 -m scripts.checks.key_source --helper SIGNED_HELPER \
  --sqlcipher-prefix SQLCIPHER_PREFIX
```

大写路径均由调用者提供，钥和存储目标不进入参数或环境。构建并不自动取得签名资格；上述命令不是本轮未执行成功路径的验收证明。
