# ADR-0028：Linux计算worker的系统调用边界

- 状态：Accepted，仅Linux私有适配；运行资格限于已有实际证据。
- 日期为 2026-11-13，参考平台范围于 2026-11-14 更新。
- 保留逐次调用的新进程和新 VM。隔离与资源约束按目标系统验证。
- 关联：[worker契约](../contracts/host/worker.md#linux计算进程的系统调用隔离)、[权限基线](../security/sandbox.md#必须纳入的权限基线)、[平台矩阵](../clients/platforms.md)及[实际证据](../development/history/isolation.md#linux计算worker隔离)。

## 决定

Linux计算worker在读取不可信请求之前，以固定Rust规则经seccompiler生成并安装seccomp BPF过滤器。默认动作是终止进程，允许名单只保留本次匿名通道和计算所需操作；安装同步覆盖已有线程，后续禁止派生进程／线程及执行其他程序。固定规则由worker私有适配拥有，插件、manifest、SDK及Host授权均不能添加系统调用例外。

同时收紧、回读64MiB整进程虚拟地址上限并禁用dumpable，保留原CPU、FD、core、文件增长、派生进程及VM限制。任何安装、同步或核验失败均拒绝执行。逐调用新进程／VM、父端原绝对期限和直接child回收保持；不引入常驻worker、容器管理器、额外权限服务或另一套执行协议。

Linux父线程意外退出的生命周期约束也归同一私有适配：读取请求前核对匿名socketpair内核peer与直接父身份，设置并回读不可由过滤后代码解除的parent-death SIGKILL，再复核父PID。沿既有nix安全封装完成，不加监控线程／轮询、生产subreaper或父端通用进程树owner。创建线程须覆盖同步调用寿命，系统init／监督器负责宿主死亡后已终止child的回收；race处理、转交通道拒绝和平台范围由同一worker契约维护，实际验证见[进度](../development/history/isolation.md#linux宿主退出与worker终止)。

Linux入口同时检查实际继承FD集合，额外FD或缺少真实procfs即在读取请求前拒绝。这是进入计算边界的条件，避免仅禁止使用却持续持有宿主的连接或锁；采用既有nix的目录／文件系统安全API，不遍历关闭不属于本入口的句柄，也不修改父进程资源。预算、失败、exec前限制及真实内核证据由同一契约与[进度](../development/history/isolation.md#linux继承描述符准入与资源释放)维护。

选择上游rust-vmm维护的seccompiler安全API，关闭默认特性，只复用已锁定libc。过滤器无需插件可编辑的JSON前端或新原生构建；workspace不增加unsafe。依赖版本、来源、安全查询及限制由[技术政策](../development/technology-policy.md#linux系统调用过滤依赖)维护。Linux专属依赖和实现只属于worker，不进入平台无关核心、协议或SDK。

## 平台与取舍

Linux／NAS 是强隔离的优先验收目标。macOS 按第一方参考范围验收。Linux参考VM中的server库／认证TLS／SQLCipher／逐调用worker组合已完成本批功能、拒绝、硬资源及低可用内存恢复验证；包括self-exec、父信号／内存、设备、共享内存、通道复制和dumpable恢复的原生反例。实际内核、产物、失败及资源范围见[本批记录](../development/history/performance.md#linux参考组合与回复背压修复)。此决策不把VM等同实体NAS部署，不豁免25ms性能、不开放第三方，也不授予其他平台资格。

seccomp是Linux内核机制，支持架构、实际libc／运行时与部署内核分别取证。当前真实内核运行只覆盖aarch64-unknown-linux-musl和记录的Alpine内核；源码支持x86_64、riscv64不等于已有运行资格。系统缺少所需机制时明确拒绝，不能退回未过滤执行。

macOS继续按已有App Sandbox目标的有限拒绝证据限定，其自身容器及IPC边界另验；不使用已弃用sandbox_init／sandbox-exec。Windows需要相同契约下的原生窄适配及实际证据，当前不可用；Android、iOS的进程、代码分发和生命周期也分别评估。各平台无需共用一个OS实现，不以兼容为由弱化边界。

macOS的`taskpolicy -m`不能单独或仅配合当前App Sandbox／Unix限额充当不可信计算的不可解除内存边界：本机签名合成进程可经SETEXEC重新提高限额，见[实测否决](../development/history/performance.md#macos继承资源拒绝与内存边界核验)。因此该候选不进入生产启动链，也不作为macOS硬资源出口已完成的依据。受信、合作型进程在有限诊断中使用该策略，仅说明该次资源条件下的行为。

过滤安装发生在exec／加载器之后、请求读取之前，部署须保护可执行文件和加载依赖。地址空间上限不是物理RSS配额；过滤不解决内核漏洞、计时／微架构侧信道或失陷部署。真实内核拒绝、错误／超时回收和新调用恢复只验证对应计算边界，不授予任意第三方插件、全平台、正式服务端部署或长期资源资格。
