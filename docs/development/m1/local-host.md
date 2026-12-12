# M1 本地宿主实现与验证记录

记录起始日期：2026-11-04。M1本机第一方参考范围已有限验收；本地开发契约已交叉评审，正文中的历史测试保持各自日期与身份；本文件维护授权、VM、SDK 和 CLI 基础行为及其证据，独立执行进程见 [worker 记录](worker.md)，当前检查范围见 [进度台账](../history/evidence.md#当前证据与未验证)，里程碑状态见 [进度台账](../progress.md)。验证依据见 [ADR-0006](../../decisions/0006-rust-runtime.md)，行为见 [本地契约](../../contracts/host/plugin-host.md)。

此前 [包准入切片](package-admission.md)把CLI的run/inspect及全部fixture接入共享允许名单，删除重复loader，执行函数只借用不可变Package；组件snapshot读取授权见[组件记录](widgets.md#快照读取授权)；当前workspace验证、产物与未测范围统一见[进度台账](../history/evidence.md#当前证据与未验证)，独立保护验证不进入宿主依赖。下列全检、交互和审查结果分别对应当时的日期与版本。当前网络和性能须按当前版本验证。

## 本地调用的期限报告传递

2026-11-04，确认本地worker适配把ExecutorError立即压成静态码，授权与组件回调也只能返回静态码，原父端DeadlineReport无法到达CLI。本轮在本地action边界定义唯一CallError，只拥有静态code及可选原报告；From<ExecutorError>仅为DeadlineExceeded保留报告，静态码、VM期限、取消、回收/协议/授权错误不构造报告。local_execution::evaluate、execute_authorized、组件mount/dispatch及CLI执行路径原值传递；Snapshot解析、快照读取和动作取得仍保持静态码，经执行边界转换。没有错误槽、共享状态、公开故障注入或旧执行入口，错误不保活Host、票据、VM、通道或进程；受保护操作及最终提交顺序保持。规则见[本地](../../contracts/host/plugin-host.md#错误与验证)、[组件](../../contracts/host/widgets.md#状态动作与提交)与[worker](../../contracts/host/worker.md#宿主期限诊断)契约。

CLI主入口唯一写原code首行；带报告时再写worker_deadline前缀、原数值报告的单行JSON及LF并刷新。写入/刷新失败仍退出1，不重试或回退stdout，worker子端仍只输出原响应帧。该批current_exe内部模式及1秒父期限、100ms VM预算和执行器优先级保持；当前专用worker按宿主父目录固定安装布局定位，期限／VM预算与取消／清理优先级继续保持。性能工具删除LocalState.deadline、可变传参和提前截取报告的旁路，统一从同一次返回CallError提取code/report；原最多8报告样本、统计、限额和失败保态门槛保持，没有运行性能负载。

扩展既有真实组件计数旅程：合法挂载/递增→实际VM超时（无父报告）保态→复用原Python response-eof-then-hang夹具触发750ms父期限→逐值确认实际ExecutorError报告通过授权及dispatch后保留→同会话新动作/reset→撤权拒绝且无报告→重授予/新挂载/实际worker恢复。故障必须实际达到exchange、请求完整写入、响应及EOF已观察且进程退出尚未观察；不满足前提明确失败。mount另以捕获的同一Copy错误做受控传递验证，不称第二次真实worker故障。新增主入口私有Write旅程覆盖普通诊断、最大数值报告不超过1024字节、首行/前缀/JSON/LF各处断写、flush失败及新输出恢复，VM/取消/回收/协议错误无报告。前者验证真实执行边界，后者验证格式化输出；本轮没有向实际CLI注入父期限故障，也没有逐PID/FD独立审计，执行器原清理旅程及owner负责资源证据。

| 本切片检查 | 实际结果与日志 |
| --- | --- |
| 定向真实组件旅程 | 1项通过，已包含于最终workspace，不重复计数；`.cache/next-implementation/component.log` |
| 最终workspace非网络功能 | 默认并行、原期限下191项功能＋1doc通过，含startup7，14项真实网络过滤、1项独立性能忽略；`workspace.log` |
| 真实CLI确认与恢复 | 原raw PTY旅程1项通过，安装/必需权限满行拒绝→新CLI合法批准/实际worker执行与撤权；ResourceWarning作为错误，`consent.log`。不外推实际CLI父期限诊断 |
| 格式、静态及构建 | 最终fmt、all-targets Clippy（-D warnings）及锁定离线workspace Release通过；初fmt仅因两测试文件换行失败，修正后通过，`format.log`、`format-final.log`、`clippy.log`、`release.log` |
| 文档与身份 | 文档检查、205文件基线/当前源码、完整差异、命令/日志、六份实际包及Release摘要统一见`.cache/next-implementation/validation.json` |

检查均有180秒外层监督及finally进程组清理，无遗留后代报告；不等于独立OS进程树审计。CLI 适配和组件测试覆盖 CallError、执行边界与输出。性能测试已改用相同调用路径。三份既有Reviewed契约保持原接口/修订/协议版本，增量范围经只读核对；无缺陷红测或历史根因结论。SDK/Web/Python、依赖/六参考包/允许名单及自有0.1.0保持；未执行真实TCP/TLS、浏览器、性能负载或外部研究。当前64KiB性能路径此前已单独保留报告，不能把本次CLI改进当作其历史证据缺失原因；历史startup、64KiB/并发4 worker期限、事件129.5ms长尾和M1四组出口继续开放。

## 确认输入的满预算拒绝

2026-11-04，本地CLI的prompt原先读取最多129字节，confirmation却只允许128字节含LF。收到恰好128字节且无LF时，输入已不能成为合法完整确认，读取仍等待第129字节或EOF。本轮由私有MAX_CONFIRMATION_BYTES统一读取与解析预算，满预算残行明确返回confirmation_too_long；128字节含LF、CRLF占两字节、短残行EOF拒绝、完整坏UTF-8及单个y同意语义保持。提示先成功输出再读取，错误沿原run返回并释放Host/包，不进入后续批准或执行；没有新线程、超时、输入框架或旧接口分支。规则见[本地契约](../../contracts/host/plugin-host.md#错误与验证)，不改变终端行规程的输入交付，也不提供交互硬期限。

新增scripts/tests/test_cli_consent.py的一条真实PTY旅程，slave设raw模式，分别在安装提示、已合法安装后的必需host.echo提示发送恰好128字节无LF，保持master打开，不补第129字节或EOF。旧生产先锁定离线重建，consent-red日志记录两个子场景在各5秒观察窗口后仍未结束，最终两个None!=1断言失败，退出1；两次故障都已kill/wait并关闭PTY和stderr。后续新CLI以128字节含LF完成安装、128字节含CRLF批准必需能力、显式拒绝可选status，完成真实执行及撤权并退出0；上述恢复断言在两条红断言之前已经通过。修复后同一方法全部通过，consent-green退出0，耗时1.074秒；这不是延迟基准或生产期限。单元原方法补充128/129字节残行的精确错误，不增加镜像测试方法。

测试每次等待至多5秒，stdout/stderr非阻塞并行收集，合计8192字节预算加一字节越界检测；每个CLI独占进程组，finally复用现有回收器kill/wait并关闭自有描述符，全部子进程收尾后才核对业务结果。测试只使用合成确认和已审阅第一方包，不代表真实用户批准或可信UI验收。旧红仅证明等待超预算输入，不能据缺少成功标记推断具体worker启动状态。

最终默认并行workspace190项非网络功能＋1项文档测试通过，含startup7项，13真实网络过滤、1性能忽略；最终格式、all-targets Clippy（-D warnings）及锁定离线Release通过。首次格式检查仅因if开括号换行失败，修正后format-final通过，不作为行为红测。完整命令、原始红绿日志、文档检查、204→205文件基线、精确源码/测试差异及产物摘要见`.cache/host-confirmation/validation.json`，每项检查180秒监督并finally回收。SDK/Web/依赖/六份参考包与策略及0.1.0保持，未重跑SDK/Web或执行真实网络、浏览器、性能负载及外部研究。

使用 PTY 验证了终端行为，并核对实现、测试及修复前的失败证据。历史startup期限、64KiB/并发4 worker超时、事件129.5ms长尾及正式身份/存储恢复/隔离与M1出口继续开放，不以本次通过或删除等待声明低配资格。

## 有界数据解析与输出借用

2026-11-04，分区复核当前核心/包准入、内存保护与runtime/executor，未发现本轮可确认的新普通授权旁路、错误接受或资源遗漏。针对已有维护边界，将manifest.rs中同时承担的通用JSON职责迁入私有json.rs；manifest只维护包声明/权限，json独占大小/深度/安全整数常量、seed/visitor和parse_json。公开错误改为无内容的JsonError，ManifestError仅描述manifest；两者保留固定类别文案，无原始输入或异常正文。未发布Rust接口直接切换，旧混合解析块及JSON错误别名不保留，不新增通用trait、解析框架或依赖。

迁移前后完整parse_json及seed/visitor逐字比对，除4处ManifestError→JsonError外相同；Manifest剩余代码亦按删除迁移段/专属导入及常量、修正错误文案机械核对。Host/包策略、runtime/executor、组件与事件消费者继续在各自边界映射原静态错误，不改SDK、线协议或授权。当前第三方解析依赖、共享原始样例与预算保持，不通过去重删除跨信任边界校验。

runtime在原UTF-8字节上限之后借用VM的CString完成核心校验，成功才to_owned。非法Unicode、超深等拒绝路径不先生成额外Rust返回字符串；成功解析临时Value在语句结束时释放，随后才复制最终String，两者不再重叠存活。原复制后deadline、Context外pending jobs/最终deadline及VM资源回收保持。不引入分配计数接口或为本次可逆整理新增实现镜像测试，也不将重构冒称漏洞红测。

既有核心19项与runtime18项定向通过，已包含于默认并行workspace188项非网络功能＋1doc；startup7项亦已含，13真实网络过滤、1独立性能忽略。回归继续覆盖原始JSON样例、重复键/Unicode/安全数值/精确字节/深度32与33，以及真实worker授权、失败、VM释放和新调用恢复。完整命令、202文件基线与当前源码、机械迁移证据、原始日志及构建产物摘要统一见`.cache/json-boundary/validation.json`。此为职责与复制顺序整理，没有运行真实TCP/TLS、浏览器、性能负载或外部研究；未改变测试源码和SDK/Web/Python，未重跑它们的独立检查。

将 JSON 校验职责与调用方分离，对照迁移前后的行为，并复核借用顺序、Rust 契约及内存保护。自有版本保持0.1.0，无新线程或第三方依赖，六参考包与允许名单保持；没有性能收益或低配资格声明。历史startup、64KiB/并发4 worker期限及事件长尾仍未定位，M1剩余项按进度保留。

## 数值包装对象的输出校验

2026-11-03，已修复Number包装对象非有限结果被原生stringify静默转换为null的问题。旧实现的回归测试实际得到Ok("null")；修复后返回invalid_output。内部有限但Symbol.toPrimitive返回NaN同样拒绝；内部NaN而自定义转换返回5仍接受，不用内部槽代替实际ToNumber。

运行时在插件源码前初始化私有`output.js`，捕获原生Number.prototype.valueOf、Reflect.apply、Error.isError、Object.getPrototypeOf和TypeError原型身份。原生valueOf只做不可伪装的品牌检查；只有预期TypeError品牌失败可继续，其余观察到的异常重抛，中断由VM跳过catch。品牌成功后在catch外执行一次严格ToNumber，交给既有Rust值校验，再返回primitive，避免stringify再次转换。普通对象、null原型对象和Proxy沿用原生序列化，不额外读取constructor、toStringTag或用户转换函数。

品牌失败会构造原生TypeError，QuickJS在catch前可能执行错误栈hook。因此初始化先通过原生setter将Error.stackTraceLimit设为0、prepareStackTrace设为undefined，再把两个属性固定为不可写、不可配置的数据属性；插件无法恢复hook。此为插件可见限制，适用于本次VM全部错误。每个被检查的非Number对象仍有一次已捕获TypeError的分配成本，当前没有性能/低配资格；上游错误构造内部可能降级分配失败，不声称所有内部OOM都能辨认。

可信引用留在VM跟踪的JS闭包，Rust原值校验回调不捕获JS句柄；跨两次Context::with的Persistent只归本次调用栈所有并在序列化前消费，不暴露给插件。已有所有权回归增加合法解包、NaN、转换抛错、转换循环及转换OOM五条路径，实际Runtime弱引用和中断捕获均随VM析构释放。

最终运行时18项通过，真实worker授权旅程覆盖正常提交→非法/转换异常/超时拒绝→新调用恢复，以及撤权不启动worker、重新授权恢复。workspace非网络175项功能＋1项文档、fmt、all-targets Clippy和锁定离线Release构建通过；13项net::tests过滤，1项独立性能忽略。审查按建议补上篡改内建函数后合法输出仍成功的断言，最终18项及Clippy复核通过。新Release的8次有限worker调用确认明确拒绝、单次属性/转换getter及转换、tag零次和首尾恢复，完整帧/EOF/退出与组/管道回收通过。证据在`.cache/number-validation/`；旧缺陷原始证据`.cache/number-output/`保持。已复核代码和上游异常路径，测试未独立复跑。未运行真实网络、浏览器、性能负载或官方外部研究；依赖、包允许名单及0.1.0版本保持。

## 已实现范围

| 位置 | 基础行为 |
| --- | --- |
| `crates/ekdys-core/` | 严格 manifest、有界 JSON、内存态安装/同意/启停、必需/可选权限、期限、宿主/插件/代次绑定的不透明票据及提交复核 |
| `crates/ekdys-runtime/` | 单次调用、只读资源、预算和静态运行错误 |
| `crates/ekdys-runtime-quickjs/` | 同步 JS fresh VM、数据绑定、引擎原生 JSON、堆/栈/源码/输入/输出/时限、异步拒绝、静态错误与释放 |
| `apps/ekdys-cli/` | 空宿主、只读 inspect、交互安装/逐项同意、本地合成 echo、撤权和在途票据失效；缺 TTY 或 EOF 不自动授权；实际脚本现经独立 worker 执行，最终授权仍由父端复核 |
| `sdk/ts/` | 类型、manifest/JSON 开发校验、TS 编译与测试；无运行时依赖，不提供插件自批权限接口 |
| `tests/fixtures/plugins/` / `tests/fixtures/` | TS/JS 同行为探针、27 组共用 manifest 与 22 组原始 JSON 文本样例；探针不是第一项业务插件 |
| `scripts/checks/workspace.py`、`scripts/ekdys_tools/processes.py` | 有外部超时兜底的本地离线检查入口；统一回收自有进程组并揭示遗留后代，不自动安装或升级依赖 |

本地探针不提供网络与持久化能力，故无应用流量和机密数据落盘路径；未用明文实现代替加密要求。命令只使用固定合成内容，不接入真实聊天、凭据或用户数据；构建缓存不属于业务存储。

## 环境与重现

此前执行环境为macOS ARM64、rustc/Cargo1.87.0、Node20.17.0、npm10.8.2、TypeScript7.0.2、Python3.13；这些历史工具版本不构成本次升级或正式平台支持证据。2026-11-05当前Rust固定版本与安装／显式执行方式统一见[工具链记录](rust-toolchain.md)，本机适用回归已通过。Node只用于开发编译和测试，未进入产品运行时；其维护线仍按技术政策单独复核。

按[SDK说明](../../../sdk/ts/README.md)准备 Node.js 24.22.2（或同维护线的兼容新版），确保 `node` 和 `npm` 在 PATH 中，再安装锁定开发依赖（官方 HTTPS 源，网络可用时）：

```sh
export CARGO_HOME="$PWD/.cache/cargo"
rustup run 1.99.1 cargo fetch --locked
npm ci --prefix sdk/ts --ignore-scripts --no-audit --no-fund --registry https://registry.npmjs.org --cache .cache/npm
```

本地检查默认使用仓库内 Cargo 缓存，也允许已有 `CARGO_HOME` 覆盖。运行前先准备依赖。负向 VM 测试有合作式中断。工作区检查为 Rust 测试产物编译设 600 秒外部超时，为完整 Rust 测试执行设 240 秒，其余命令各为 180 秒。目前检查入口要求 POSIX 进程组回收：正常/非零退出、超时、SIGTERM 或 KeyboardInterrupt 均执行整组收尾并等待直接子进程；直接进程已退出而组内仍有后代时明确失败，不能用零退出码掩盖遗留进程。其他环境明确拒绝，待实现可靠的进程树管理后再扩展检查支持。

```sh
python3 -m scripts.checks.workspace
```

启动空宿主或检查示例（无需批准、不执行插件代码）：

```sh
CARGO_HOME="$PWD/.cache/cargo" rustup run 1.99.1 cargo run --locked --offline -p ekdys-cli
CARGO_HOME="$PWD/.cache/cargo" rustup run 1.99.1 cargo run --locked --offline -p ekdys-cli -- inspect tests/fixtures/plugins/probe-js
```

本地终端交互体验（仅运行自己审阅过的第一方探针）：

```sh
CARGO_HOME="$PWD/.cache/cargo" rustup run 1.99.1 cargo build --locked --offline -p ekdys-cli -p ekdys-worker --bins
CARGO_HOME="$PWD/.cache/cargo" rustup run 1.99.1 cargo run --locked --offline -p ekdys-cli -- run tests/fixtures/plugins/probe-js
```

构建命令同时生成同目录的宿主与`ekdys-worker`；单独`cargo run`只构建宿主，不能代替完整安装布局。迁移时同时放置并保护两文件，缺失worker明确拒绝。

逐项输入`y`才允许，其他输入或无换行EOF拒绝；可拒绝可选status，必需echo被拒绝则不能启用。当前交互只验证流程，不声称具备图形界面或平台可信输入资格。自动检查的`fixture PACKAGE_DIR`仅用于完整准入且角色匹配的合成probe，`widget-fixture PACKAGE_DIR`仅用于相应合成组件；两者显式接收目录，不依赖编译时源码位置。受信测试夹具的自动批准不扩大到其它参考角色，不能用于外来包或真实数据。

## 实际验证

2026-11-02 在上述 macOS ARM64 环境执行 `python3 -m scripts.checks.workspace`，退出码为 0。下表只列基础模块的检查；当前 workspace 统一检查总数及事件/浏览器结果单一维护在 [事件记录](events.md)，执行进程证据见 [worker 记录](worker.md)，独立性能测试见 [性能基线](performance.md)。

| 检查 | 实际结果与证据范围 |
| --- | --- |
| Rust 格式 / Clippy | `cargo fmt --all --check` 与全部 workspace/target 的 Clippy（`-D warnings`）通过 |
| 基础模块 Rust 测试 | 覆盖核心授权、JS 适配、CLI、executor/实际 worker 与组件集成；含 1,024 轮生命周期、借用校验及宿主原始 action 校验回归；当前统一检查总数与各层证据见 [事件记录](events.md#已执行的回归与修复) |
| TS SDK | 基础 manifest/JSON 7 项回归及类型检查通过，原始样例共用；完整 SDK/组件/事件/Web 计数见 [事件记录](events.md) |
| 原生泄露检查 | 2026-11-01 macOS `leaks --atExit` 检查未变动的 VM 所有权回归中 15 种路径，退出码 0，报告 `0 leaks for 0 total leaked bytes`；仅为该次退出快照，本次统一入口未重跑原生工具 |
| 本地执行闭环 | 空宿主报告零插件；JS 与编译后 TS 探针均完成合成 echo、撤权和旧票据拒绝；未输出 payload |
| Python 工具回归 | 最近全量为认证切片32项通过，`ResourceWarning`作为错误；本轮无网络定向18项通过，真实TLS/CLI及浏览器执行仍受权限限制，不能将旧全检作为当前源码通过，见事件记录 |
| 文档检查 | 58 份 Markdown 的必需文件、支持的内联本地链接/图片与锚点检查通过；不解析引用式/HTML 链接或验证外部网页、产品安全 |

另通过工具提供的终端交互模拟执行 `target/debug/ekdys-cli run tests/fixtures/plugins/probe-js`：安装/必需权限允许、可选权限拒绝时探针成功并撤权；必需权限拒绝时以 `permission_denied` 退出；安装确认留空时以 `installation_cancelled` 退出。仅模拟第一方合成测试，不把自动输入解释为真实用户授权或可信 UI 验收。无换行 EOF、超长及无效编码的默认拒绝由 CLI 针对性测试覆盖。

本地基础切片的Release构建、空宿主及JS/TS探针证据按各自记录保留；当前产物与未测范围统一见 [进度台账](../history/evidence.md#当前证据与未验证)。合成事件启动/RSS/延迟的局部测量见事件记录，尚未测量真实产品吞吐或耗电。

本轮还进行了核心/CLI、JS 适配及文档一致性的静态交叉审查，修正默认拒绝、能力提交复核和契约描述偏差。该审查与测试均不是独立安全审计；远端 CI、其他操作系统及真实客户端未运行。

## 代码审查与资源所有权

2026-11-02 全面复核当前自有 Rust、TS、Web、示例、测试、构建配置和 Python 工具，按核心/VM/执行器/本地宿主、事件/网络/队列、SDK/Web/脚本分区审查，并核对跨层依赖与最终集成。本轮修复执行器、事件/网络及开发工具中的故障处理、资源回收与重复分配问题；保留核心、VM、SDK 各自的信任边界校验。所有直接依赖均有实际用途，工作区依赖无环，网络依赖只进入独立事件包。当前已修复问题及回归依据如下：

| 问题 | 修复与回归依据 |
| --- | --- |
| Rust 默认浮点解析与 JS 舍入不同，可错误接受接近 `1` 的版本数值或改变 payload | 启用 `serde_json/float_roundtrip`，共用原始文本覆盖 `0.99999999999999994`、安全整数边界、科学计数与最小次正规数 |
| 重复 JSON 键覆盖前值，可在 SDK 隐藏非法 Unicode/溢出值，或在值校验前隐藏超深容器 | Rust 在 serde visitor 中拒绝重复键/超深容器；SDK 复用有界文本键扫描，正确返回 manifest/JSON 错误类别；共享样例覆盖转义后同名键和被覆盖的非法值 |
| Rust 派生 enum 反序列化额外接受 `{"host.echo":null}` 对象 | 能力字段严格按字符串反序列化，manifest 与 action 同用；两端 manifest 原始文本与 CLI action 均有回归 |
| 用途文本中的 Unicode 双向/行格式字符可干扰终端权限呈现 | 受信 CLI 转义用途文本，保留正常中文显示；测试核验特殊字符不再直接输出 |
| 边界验证/常量易漂移，短暂休眠增加测试不稳定成本 | CLI 复用核心上限；VM、executor 和最终 action 接受分别守住各自信任边界，action 内部只解析一次文本；过期提交测试直接设置内部单调期限，无短 TTL 或 sleep 竞争；未引入时间框架或新依赖 |
| 检查/基准脚本只在异常路径清理进程组，正常或非零退出的直接进程仍可遗留关闭 stdio 的后代 | 共用 `scripts/ekdys_tools/processes.py`，所有终态均杀组和 wait；直接进程退出后仍有组成员则明确失败，基准写入 failure。8 项真实进程回归覆盖退出 0/7、超时、SIGTERM/SIGINT、后代回收与后续新命令恢复，保留原中断退出语义 |
| worker 性能检查把常规 fixed_arrival 的超时计为可接受容量损失 | 只有 stress 的适用场景允许按容量损失记账，常规负载的非预期超时明确失败；真实死循环 worker 验证常规拒绝判定、过载记账和后续合法调用恢复，原失败记录继续保留于 [性能基线](performance.md) |
| CLI、组件集成及性能场景各自实现 action 授权提交，测试未直接验证生产边界 | 提取窄的 `apps/ekdys-cli/src/host/action.rs` 供三者共用，删除两份镜像；入口独立验证原始有界 JSON、精确字段与最终能力/票据，新增非法输出及精确 64 KiB/超一/恢复回归 |
| Unix 非 UTF-8 命令行参数触发 `args()` panic | 改为 `args_os()`，保留系统路径编码；实际 CLI 进程测试核验非法命令/夹具名返回静态 usage，非 UTF-8 路径进入普通查找错误 |
| worker 请求先复制 source/input，再复制编码后的帧；事件应用输入及快照为序列化另建 state/view 深拷贝 | executor 用私有 BorrowedRequest 借用调用方文本，在一个自有 Vec 中预留帧头并直接序列化；应用输入/快照借用 engine 数据直接生成有界自有 JSON。保留公共 owned Request、帧/JSON 校验和最终提交复核；精确帧上限、超限/中途编码失败及真实 worker/组件操作继续回归 |
| worker 匿名通道读写将 Interrupted 当成传输故障 | 非阻塞监督中重试被中断的读写，仍由原取消与截止界限退出；不改变协议、EOF、错误分类或直接子进程回收责任 |
| 引擎只读查询及提交各自深拷贝完整视图，Commit 还保留无人读取的 view；测试辅助接口进入生产公开面 | Engine 保留视图唯一所有权，只读访问借用且照常检查授权，全部校验后直接转移新视图；移除 Commit.view，将无连接 guard 的 dispatch、克隆校验包装和队列遍历限制在测试构建；既有引擎/共享样例及网络回归保持 |
| actor 连接条目释放或异常退出时未由本层立即通知网络停止，管理失败还丢失静态错误码 | Client 析构设置其 close 标志，actor 的退出 guard 设置 shutdown；连接替换、断开和异常收尾共用同一释放责任。管理失败保留静态 code，删除 metrics 的不可达兜底，既有两主体故障恢复链核验旧 owner 失效与资源释放 |
| 网络连接 owner panic 后 listener 仍继续接入，poisoned 会话锁导致 Lease 清理跳过活动槽释放 | owner join 发现 panic 立即通知 shutdown、停止接入并 join 其余线程；Lease 只为释放现有资源取出 poisoned guard，不清除 poison 或恢复认证。真实 TLS 流程验证活动连接废止、出站队列归零与新 Net 正常工作 |
| 登录/退出内部故障与 HTTP 读取失败被混作客户端拒绝，WebSocket 正常关闭未写出关闭确认 | 内部故障在锁外返回固定 503 正文并保留失败终态，传输失败与协议拒绝分开计数；关闭帧在原写截止内写出并 flush TLS 后释放 Lease。同 Cookie 重连、截断/尾随请求和故障后新登录/输入均有真实 TLS 回归 |
| 页面认证无截止可能永久等待；串行等待旧登录阻塞退出与后续登录，放开顺序又可能受迟到 Cookie 影响 | 单个当前操作拥有取消控制器与5秒计时器，超时取消并等待 Fetch 终态；退出先废止本地权限，再取消/等待旧登录并发送退出。Web 回归包含 Cookie 先于 continuation 生效、迟到响应丢弃、主动取消、超时和显式恢复；未知操作不重试，真实 Cookie 证据见事件记录 |
| 扩展在停机时panic或失败，Engine析构join后丢弃终态，主入口可能按成功退出 | 正常路径显式取消/清队列/join并返回静态结果，actor及主入口逐层保留未处理失败；先废止客户端/输入再等待扩展。正常取消与晚成功不提交，析构仅作复用的安全兜底；完整操作链验证错误优先级、资源回收与新实例恢复，见事件记录 |
| 登录后无首状态，或输入已发送却未收到结果且连接仍打开，页面持续等待 | 当前 socket 的首状态或 pending 输入独占一个5秒响应等待；超时废止本地连接与输入，保留未知结果/请求号，显示显式恢复入口。快照、错 ID 结果不能确认 pending 或延长期限；32项 Web 回归覆盖旧计时器、应用停启、关闭/协议/发送失败及重新登录。实际 TLS/浏览器取证状态见事件记录 |
| 浏览器 DeleteSession 解码/中断、ServerProcess reader join 或证书初始化失败可能跳过资源释放；reader 的 EOF/读取错误/满队被延迟为超时 | Browser/ServerProcess 用 finally 关闭控制 socket、管道并回收其进程，证书 fixture 用 HTTPServer context 管理；ServerProcess 以有界队列和短锁发布静态终态，拒绝超出 4 KiB、缺换行及无效编码。6 项资源回归包括真实 metrics→控制损坏→close/join→新 ServerProcess 恢复；EOF 前完整响应保留，通道损坏不回显正文 |
| SDK 存在无人使用的 EchoAction 特化类型 | 全仓核对只有声明后删除；调用方统一使用现行 PluginAction，TS/JS、host.echo 能力及校验不变，未保留别名或兼容路径 |

资源所有权和释放依据：

| 资源 | 所有者、释放路径与验证范围 |
| --- | --- |
| 插件 manifest / 授权 | Host 独占；卸载移除条目，最多 128 个插件。测试验证数量上限、卸载释放名额、同 ID 重装不继承授权 |
| 调用票据 | 自有 ID 字符串及数值，不持有 Host/插件/VM；不在宿主积累在途登记。跨宿主/插件、撤权、到期、重启/重装均验证失效 |
| VM / Context / JS 值 | 每调用独占 Runtime，私有执行函数只借用它；返回仅 Rust 自有 String。Context 及值在 Runtime 前释放，不使用持久 JS 引用 |
| 中断回调 / 待处理任务 | 回调只捕获原子标志，不捕获 VM；任务不排空执行，随 VM 析构。15 种成功/错误/超时/OOM/异步/初始化失败场景用 Runtime 与捕获资源弱引用验证释放 |
| 包文件 / 源码 | 读取函数作用域独占 File，返回有界自有源码。测试在读取后改写并删除原包，快照仍保持原行为；覆盖精确大小、超限、非普通文件、符号链接、无效 UTF-8 |
| CLI / 检查子进程 | CLI 返回 ExitCode，保留作用域析构；检查/基准 runner 拥有其启动的 POSIX 进程组，所有退出路径终止整组并 wait 直接进程，已退出 owner 的遗留后代明确失败。8 项真实清理回归覆盖退出、期限、中断及新命令恢复；不是 OS 沙箱或 Windows 进程树验证 |
| worker 请求 / 帧 | source/input 在父端编码期间借用，调用方仍拥有文本；编码器只拥有一个局部帧，失败整体丢弃，worker 解码后拥有 Request。监督器独占匿名通道与直接子进程并在返回/析构回收，不改变取消与截止责任 |
| 扩展故障诊断 | Engine 独占失败计数和最近静态码，出队校验/创建/执行提交各终态只记录一次；actor 通过管理快照读取，成功/启停不擦除，失败不制造业务广播；只保留固定空间，不存正文或错误列表 |
| 事件引擎 / 应用状态 / 视图 | actor 独占 Engine，应用插件定义领域转换，引擎校验并提交；state/event 与当前视图仅在序列化期间借用，跨队列输出为自有 String；输入、授权、连接或实例失效后不得提交。Client 析构关闭其 owner，actor 退出通知 shutdown |
| 管理输入 / 后台线程 | app 独占两个 JoinHandle 与退出读端，actor/network 各独占通知另一端至退出；ControlInput 从审批到管理复用一个固定缓冲并只借用系统描述符，owner EOF 优先唤醒，停机后两个 join 均执行，实际错误不被输入取消掩盖；无 stdin 线程或周期轮询 |
| Listener / 连接 / 出站队列 | Net 持有 listener 与连接线程句柄，owner panic 立即停止接入，停机 join；Lease 持有连接代次与关闭标志，析构释放活动槽，会话锁 poison 时仅取 guard 清理并保持认证失败。正常 Close 在写截止内确认后释放；actor 只留有限 Sender/close/期限，Receiver 释放消息且锁外析构，QueueMetrics 不保活队列或内容 |
| 扩展投递 / 后台执行 | Engine 只持一个 InFlight 与最多八个 Delivery；取消清队列并通知执行器，poll或显式停机take后join一次，不detach；收尾未处理的非取消错误经actor/主入口返回，晚成功不提交。Drop复用同一收尾作为异常展开兜底，不再次panic；开始与提交分别复核应用/扩展票据 |
| 页面认证 / socket / 草稿 | 页面持一个当前认证操作，操作独占 controller/有限计时器，请求终态清理；退出取消并等旧登录结束后再请求，立即废止本地 socket 身份。socket 的首状态/pending 等待只持一个临时计时器，空闲无等待；绑定 socket 与等待对象身份，清理视图一并释放。pending 仅绑定本次输入，旧回调不复活权限；服务端仍是会话/授权权威，取消或等待超时不撤销已到达服务器的操作 |
| 浏览器验证资源 | Browser/ServerProcess 各自创建并回收进程组、控制 socket/管道；ServerProcess 独占有界控制队列及静态 reader 终态，读线程由 ServerProcess join，失败唤醒等待者。证书 HTTPServer 管理自己的 socket/服务线程，Sampler 由负载调用方 finally 停止；临时目录在资源收尾后清理 |

边界覆盖还包括深度 32/33、字节上限和相差 1 字节、多字节字符、identifier/purpose 长度、全部零预算与期限溢出、空输入/EOF、必需/可选拒绝、非法期限、能力改写、缺 handler、非法/稀疏/循环输出、递归栈耗尽、getter/toJSON 死循环及失败后的新调用。

生产入口拒绝旧 WSS 封套。拒绝行为由回归测试覆盖。本轮替换复制/编码与进程清理实现后直接删除旧路径，不保留兼容分支，未新增常驻 worker/线程或无界缓存；Unix 事件入口的窄依赖和固定退出通知成本见 [生命周期记录](events.md#后台退出与管理输入收尾)。本地组件契约、TS/JS 支持及事件视图的严格修订/独立追加语义均有当前调用方，属于不同有效能力，不能当作废弃实现移除。测试进一步按用户操作链核对所有权与恢复，流程及证据范围见 [事件记录](events.md#业务流程与测试边界)。

2026-11-01 在 macOS 27.0.1 ARM64 执行的原生泄露检查覆盖当时的 VM 所有权路径，退出码为 0，报告 `0 leaks for 0 total leaked bytes`。当前代码整理仅迁移该执行实现与 15 种释放路径回归；重现时先运行 `cargo test -p ekdys-runtime-quickjs --no-run --locked --offline`，再以输出的实际二进制路径执行 `/usr/bin/leaks --atExit -- <测试二进制路径> vm::tests::runtime_and_interrupt_capture_are_released_on_every_exit_path --exact --test-threads=1`。本轮未重跑原生泄露工具；旧结果不能作为新二进制的退出快照。初次沙盒内检查无法取得该测试子进程 task port，曾通过工具授权在沙盒外重跑；工具仍提示进程不可调试、内存内容可见性受系统限制，未改变签名或系统安全配置。

上述弱引用验证证明本层所有权引用已释放，原生工具结果仅覆盖此次测试的退出快照，不能证明第三方引擎所有路径或长期运行零泄露。直接 worker 的取消与回收另见 [执行进程契约](../../contracts/host/worker.md)。本地 worker/组件的性能基线见 [性能记录](performance.md)，当前事件视图复制清理后的常规/极限/60 秒证据见 [事件记录](events.md)。保留跨信任边界校验及有界线性查重，不为缩短代码改调度、引入缓存/常驻 worker 或新依赖。持续句柄压力、生产长稳、模糊测试或独立安全审计仍无证据，不能外推到后续线程/异步插件资源。

## 契约交叉评审

2026-11-03，对照提供方、调用方、共享原始样例和既有测试修订并复核本地插件契约。评审者是同一协作任务的代理，不是独立安全审计方。修订只澄清当前实现，没有改动生产代码、SDK、样例或测试；该受限开发契约登记为 Reviewed，未发布公共 API。

| 评审项 | 实际范围与结论 |
| --- | --- |
| 提供方与调用方 | `ekdys-core` 的 manifest/JSON/Host，`ekdys-runtime`，宿主 action/包读取/CLI；调用方包括 CLI JS/TS 探针、组件集成与授权性能入口，以及 TS manifest/JSON 校验器 |
| 发现与处置 | 明确 action 的精确两字段及任意有界 payload，区分 CLI 恒等探针与 status 返回；列明 128 个插件及 Allow 的非零/最多 3,600 秒预算；拆开停启保留有效授权与卸载删除授权，两者均废止旧票据 |
| 状态及所有权 | Host 独占声明/授权，票据不保活 Host/插件/VM；求值前拒绝与最终 action 复核分别执行；包源码是自有有界快照，文件不跨调用保留；fresh VM 和捕获资源的正常/故障释放路径与契约一致 |
| 测试核对 | 核心控制面、宿主原始 action/包读取/确认、实际 worker、VM 预算与所有权，以及 Rust/TS 共用原始 JSON/manifest 样例；无新增测试，本轮未重新执行这些用例 |

E-CONTRACT-01 当时核对的源码摘要与两份 Release 产物均匹配 [扩展停机切片](events.md#扩展停机失败终态) 的既有验证：源码 SHA256 为 `0091afc05d893ae627df6daa84a3c3c6ae55dbb2e7a5ddc3235b55921442fcfc`，明细在 `.cache/extension-shutdown-validation.json`，Rust/SDK 日志为 `.cache/extension-shutdown-rust.log` 和 `.cache/extension-shutdown-sdk.log`。该次评审引用这些既有本地证据，没有重新执行全检、真实网络或性能；后续 executor 诊断增量的源码/产物及检查单独见 [worker 记录](worker.md#宿主期限进度诊断)，不继续使用这个旧摘要代表当前源码。

Reviewed 只覆盖内存态、受信第一方、本地同步验证的已列行为。正式身份/持久批准、恶意文件系统竞争、OS 权限沙箱、生产 SDK 和跨平台支持仍未验证；`status` 的启用状态不表示授权仍有效。worker 偶发 deadline 与事件尾延迟失败继续保留在原台账，不由契约评审关闭。

## CLI 输出故障的明确终态

2026-11-03，修复`apps/ekdys-cli/src/main.rs`的人类可读输出在断管时panic的问题。一个私有`write_stdout(fmt::Arguments)`函数短期借用stdout锁，显式写入及刷新，失败传播已有`terminal_unavailable`；确认提示写成功才读取同意，fixture前置说明失败不批准能力或启动worker。空宿主和inspect也传播输出失败，不再用返回`()`的闭包丢失结果。末尾输出直接返回同一个Result，旧打印路径已删除，没有新增字符串副本、依赖、状态、线程或重试。

主入口错误诊断向stderr显式写入及刷新；该通道失效时保留退出码1，不能保证诊断文字送达，也不递归打印或回退stdout。CLI仍返回ExitCode并保留作用域析构，worker专用stdout帧和`worker_transport`保持原边界。操作完成后的提示失败不代表操作回滚；写入成功也不证明用户已看到内容。本轮未增加输出硬期限，有读端但不消费的管道仍可能阻塞。

新增`apps/ekdys-cli/tests/cli_output.rs`的一条跨步骤旅程，启动并回收12个真实CLI子进程：空宿主、精确准入包inspect和真实组件worker闭环分别经历正常输出→启动前确定断开stdout→新实例恢复；再覆盖未知命令的stderr断开、stdout/stderr同时断开及恢复。断管使用启动前已关闭对端的本地Unix socket，不使用TCP/TLS；每个直接CLI子进程有5秒测试监督、明确kill错误处理、持有guard时wait及异常析构兜底，收集回收全部结果后才断言。组件fixture唯一输出位于实际挂载、增量、旧动作拒绝、重置和撤权检查之后；prompt及fixture前置提示的顺序仅静态审查，不冒称交互终端故障动态覆盖。

旧生产定向测试实际失败，Cargo退出101，`.cache/cli-output-red.log`首个失败断言记录空宿主`failed printing to stdout: Broken pipe (os error 32)`，子进程退出101而预期1。后续旧生产子进程已执行回收，但断言未到达，不声称其旧失败也得到验证。修复后`.cache/cli-output-green.log`退出0，全部结果断言通过：stdout断开退出1且stderr精确为`terminal_unavailable\n`，stderr不可写时只核对失败退出码，不编造诊断送达证据；正常及恢复实例输出成功。host全包`.cache/cli-output-host.log`共38项通过（含1项文档测试），1项原有独立性能验证忽略，定向测试不重复计数。

本轮workspace非网络158项功能＋1项文档测试通过，18项net::tests过滤、1项独立性能忽略；格式、all-targets Clippy（`-D warnings`）、锁定离线Release及66份Markdown检查通过。命令与日志、基线/当前源码、未变manifest和Release产物的SHA-256记录于`.cache/cli-output-validation.json`；host定向结果已包含于workspace，不重复相加。SDK/Web未变，本轮未重跑；此前结果保持原日期/源码范围。

新的回归测试在旧实现上复现失败。复核调用顺序、所有权和测试监督后，补强了 guard 的收尾处理。当前证据与执行限制统一登记于 [进度台账](../history/evidence.md#当前证据与未验证)。包/SDK仍0.1.0，未改变依赖、worker协议、权限、SDK、示例或业务插件范围；当前低配性能、真实网络/浏览器及M1出口继续待验证。

## 授权代次耗尽后的拒绝边界

2026-11-04，修复`ekdys-core::Host`在代次分配耗尽时的授权缺口。旧实现的Deny与disable先分配代次，失败即返回，因此既有授权与插件状态未变；begin/validate/finish未检查耗尽，仍可放行新调用和在途结果。这是既有极限不变量的实际缺口，不是当前真实负载可轻易触发的容量问题，也不解释历史worker期限失败。

`next_generation: Option<u64>`作为唯一分配状态：最后成功分配后仍为`Some(MAX)`，有效调用和其他插件的原票据继续可用；下一次checked_add失败先写`None`，再返回`generation_exhausted`，不更新目标插件的状态、代次或授权。共享authorized路径在查找、启用状态及声明检查之后、授权时钟检查之前拒绝None，begin和最终validate/finish均经过该入口。票据原宿主/插件/代次及能力错误顺序保持，不新增重复故障标记、权限缓存、注册表或生产测试后门。

同一Host不能通过重新批准、启用或安装恢复，状态查询、计数和卸载仍可用。新Host须重新安装、明确批准和启用，不能迁移旧票据。授权关闭不会自动终止计算：事件管理入口仍先变更Host，失败后不执行原后续清理；调用方不得把失败当已停止或回收，扩展最终shutdown仍独立取消并join。该错误与原资源所有权保持明确，不在本切片增加事件控制状态或广播分支。

私有授权测试迁入`crates/ekdys-core/src/host/tests.rs`，删除原内联测试块；到期测试继续通过私有grant时间确定性验证。新增一条参数化完整旅程，覆盖Echo/RecordRead/RecordWrite、必需/可选和Deny/disable，共12条使用序列：正常授权→最后成功续权和另一插件旧票据成功→真实分配失败→新调用/在途提交及另一插件统一拒绝→原错误优先级→同Host重试不能恢复→查询/卸载清理→新Host批准恢复。使用私有计数器到达极限，不执行海量调用、sleep、网络或性能负载。

原生产仅将测试块迁为私有文件，并把测试计数器赋值/断言适配为原u64表示，实际红测退出101：Deny返回耗尽后首个begin仍放行。该红测只执行到首个失败断言，不冒称后续11条旧实现序列均已运行；源码、测试及日志保存于`.cache/host-exhaustion/`。修复后核心19项、默认并行工作区184项非网络功能＋1项文档测试通过，含startup7项；13项真实网络过滤、1项独立性能忽略。格式、all-targets Clippy（`-D warnings`）与锁定离线workspace Release重建通过，文档结果和源码/产物/六包摘要见`.cache/host-exhaustion/validation.json`及进度E-HOST-EXHAUSTION-01。核心定向已包含于工作区，不累加计数。

复核现有实现、组件、事件和记录调用方，以及管理接口的收尾语义，并为发现的缺口补充测试。自有版本、接口版本、依赖、SDK及六份参考包保持；正常路径只增加已有Host状态的一次检查，无新时钟、线程或分配，但未取得性能或低配设备资格。M1仍进行中，真实网络/浏览器、正式身份、成熟加密持久化/恢复与完整OS隔离继续按原门槛取证。

## M1 验收时的限制与后续门槛

以下限制对应本页所述的历史验收。现行安装策略见[插件包契约](../../contracts/host/package-admission.md)，当前待验项见[实施进度](../progress.md#剩余交付出口)。

- publisher是声明，没有签名认证、账号/设备身份或安全包更新系统；现有第一方产物先匹配受信内置允许名单，源码及全部manifest字节变化须重新审查。名单不证明代码安全或正式发布者身份，文件类型/大小检查仍不保证抵御恶意本地文件系统竞争或已失陷终端。
- 已有独立 worker 和有界匿名本地通道，但没有完整 OS 权限沙箱、进程 RSS 配额或独立安全评估；不开放任意第三方代码。VM 合作式中断与宿主截止/取消分层处理，均不承诺硬实时上界。
- 本地CLI易失模式的授权仅在内存、本进程、最长一小时，状态变化串行化；该入口没有持久审计、分布式授权、图形权限中心或离线恢复。独立事件服务的M2实现已有加密逐项决定、有序历史和显式恢复；完整审计、产品保管及权限中心仍须分别验收。升级扩权、发布者验证及UI按相应契约推进。
- 同步探针无模块加载/异步服务/跨插件调用/原生媒体，不代表完整插件 SDK。每调用新建 worker/VM 的合成成本已有独立基线，但业务模型、产品吞吐或延迟仍待实测。
- 本地宿主探针不提供 TLS、业务持久化或客户端壳；服务端宿主已有回环 TLS、声明式 Web 适配及合成聊天。M2已有签名主体／管理员认证、可选SQLCipher及有限独立密钥恢复；产品保管、完整恢复政策和通用事件持久提交与确认接线仍未验收。原生/Web空壳、FFI/Wasm、正式聊天可靠性、AI、音视频播放与远控尚未交付。插件交付另见[路线图](../roadmap.md)。

近期按 [第一方事件通路](../roadmap.md#第一方事件通路) 规划 SDK、事件与双浏览器组合，实现与验证范围见 [事件记录](events.md)；正式客户端交付/信任、参考部署/身份、密钥/存储及目标隔离继续按各自门槛取证。当前实现与验证为 F-03 的 VM 与独立 worker 提供局部证据，不外推整个F-03、完整沙箱或产品资格；M1有限结论和M2剩余项以进度台账为准。
