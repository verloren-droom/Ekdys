# M1 精确包产物准入记录

本页记录 M1 的历史验证。现行插件包安装与部署规则见[插件包契约](../../contracts/host/package-admission.md)。

日期：2026-11-04；本页记录当时文件打开、契约整理、原产物准入及[包目录链接的等价路径](#包目录链接的等价路径)的执行范围，验证环境为macOS ARM64开发机、Rust/Cargo 1.87.0。当前规则以[包准入契约](../../contracts/host/package-admission.md)为准，当前实现、目录句柄增量及新验证见[进度台账](../progress.md#当前结论与下一步)。本页日期、工具链与测试结果仅对应原证据，第一方受限Reviewed及[ADR-0013](../../decisions/0013-package-allowlist.md)不代表正式安装器或完整文件系统竞争防护。

## 包文件打开与句柄复核

2026-11-04审查确认，原read_regular先symlink_metadata检查路径，再直接File::open，未复核实际句柄；最终文件在两步之间换成链接时会被跟随，换成FIFO时可能在打开阶段等待写入端。完整允许名单仍会校验读取的字节，这不是授权绕过或任意代码执行结论；本轮补齐的是包启动文件的打开边界。

保留原早期路径拒绝，私有open_regular集中以Unix O_NOFOLLOW/O_NONBLOCK打开并复核同一File的类型和大小，成功后交回read_regular独占有界读取及UTF-8解码，之后仍走原manifest和摘要校验。ELOOP和句柄类型/大小错误明确package_file_rejected，其他打开/metadata错误仍package_unreadable。每个失败分支由局部File关闭；没有第二份内容、缓存、线程或测试故障注入接口，也不把普通文件打开失败静默降级。未比较前后inode，不改变祖先目录、普通文件并发修改或文件系统I/O硬期限的剩余边界。

新增一条真实文件系统旅程：正常包及原快照→检查后替换最终链接→拒绝并恢复加载→检查后换FIFO→最终打开不等待且拒绝、回收线程→目录/过大句柄拒绝→UTF-8错误→恢复加载。通过先检查路径、再替换、调用同一个私有生产打开步骤，确定性验证阶段边界；完整load另核对异常路径拒绝和恢复，不称在load内部精确注入过并发竞争。所有文件恢复、句柄/线程回收及临时目录移除先于新增断言；FIFO的1秒观察窗口只为测试救援，不是产品I/O期限。

仅把候选的两个打开标志改为0、保留句柄复核的对照退出101：同一最终测试观察到链接被跟随（无错误），FIFO直到1秒救援才结束，随后句柄检查才拒绝。对照已完成恢复和join再断言，原guarded源码由finally恢复；这不是未修改的旧生产红测。启用标志后的旅程已含于共享包6项全绿及workspace库135项、二进制27项，共162项Rust功能通过，16真实网络过滤；格式、workspace all-targets Clippy和锁定离线Release构建通过。原始源码、命令、对照、最终检查、差异及产物见`.cache/package-open/validation.json`。

复用仓库原有锁定nix 0.31.3，仅包模块新增Unix目标依赖边以取得官方平台常量；默认特性关闭、不启fs/poll。版本定义移入workspace统一维护，事件包仍仅启原poll，Cargo.lock只增加ekdys-package→nix，无新增第三方包/版本或自有版本递增。不把本轮离线复用写成重新取得最新稳定/安全公告准入；自有Rust仍禁止unsafe。该适配只发生在包加载，不逐业务消息打开文件或摘要计算；新增句柄metadata检查的实际性能未测量。

自查覆盖提供方、两个调用方、错误分类和文件所有权。对 core/protection 的只读复核未发现明确可达的缺陷。第二次评审因服务返回 403 未能执行，本包仅有内部复核记录。当前macOS/Unix证据不外推Windows/Linux/NAS、完整恶意文件系统防护或低配资格；真实网络、浏览器、负载与外部研究未执行，历史期限/长尾及M1出口仍开放。

## 包准入契约评审与代码整理

以下保留2026-11-03契约整理切片的原执行范围；当前打开规则以[文件打开增量](#包文件打开与句柄复核)及契约为准。该轮在保护/core及事件组合的只读复核未确认新缺陷后，收敛M1已有包准入关键契约，整理其本地调用方的测试边界。评审逐项核对提供方、CLI/事件调用顺序、错误、快照与授权所有权，以及既有正常→更换/失效→拒绝→恢复旅程，未发现阻断该受限契约的问题。Reviewed只覆盖第一方静态策略验证；事件/会话及正式身份/存储/隔离等契约不因此取得评审结论。

| 核对项 | 代码与调用方结论 | 本轮证据 |
| --- | --- | --- |
| 格式、预算与摘要 | 唯一策略源固定版本/最多32个摘要；严格策略解析、完整manifest及实际JS原字节摘要；无默认信任或自动加入 | 共享包5条既有流程重跑通过；Python独立按契约布局复算六包，精确对应唯一名单 |
| 文件、快照与错误 | 最终目录链接的等价写法拒绝；加载后只借不可变Package，不重读路径；load先解析manifest再读JS，admit先检查两份输入大小 | 文件/链接/上限/恢复旅程通过；契约澄清两个入口的阶段顺序，不新增错误或校验分支 |
| CLI准入与授权 | fixture仍先准入；Host独占能力授权与启停；旧磁盘内容变化不影响已准入快照，重新安装需重新批准 | 原CLI9项单测通过，包含正常源执行、源码/用途替换拒绝、撤权前置拒绝及恢复；本轮 VM 单测未运行实际 worker |
| 事件入口与扩展 | app/extension各自load成功后才询问其权限，扩展准入失败不能当None；Engine仅接收Package，受信入口批准后独立建立Host授权与最终提交检查 | 调用方源码自查；事件准入1条流程通过，受控evaluator验证拒绝时零调用、停用不执行及新合法恢复，未启动listener |
| 生命周期与成本 | Allowlist无Host/worker/后台资源，Package独占快照；仅准入哈希，不逐消息哈希；metadata/open竞态及I/O期限不由字节预算解决 | 生产代码与轮前基线等同；边界和剩余风险写回原契约，不新增框架/缓存/资源 |

原`apps/ekdys-cli/src/main.rs`中的9项测试机械移入`src/tests.rs`，保留私有访问，不增加生产导出或测试专用接口；入口从549行减为253行。相同manifest/source夹具改用原有常量；共享包测试删除重复的MAX_SOURCE数值，使用提供方公开MAX_SOURCE_BYTES，避免两套上限。源码核对验证入口生产前缀逐字一致，迁移后测试除缩进及两处常量替换外相同；未复制或保留旧测试块。代码总量没有因文件拆分被当作性能改进。

| 当前检查 | 实际结果与日志 |
| --- | --- |
| 包模块、CLI单测、事件准入定向旅程 | 5＋9＋1，共15项通过、0失败；`.cache/package-contract/package.log`、`host.log`、`event-admission.log`。事件其余62项过滤，其中包含真实网络，不称全量通过 |
| 格式与适用Clippy | workspace fmt check通过；package/host的all-targets Clippy `-D warnings`通过，`format.log`、`clippy.log` |
| 源码、产物与策略核对 | 114份轮前源码/配置基线中仅入口测试迁出及包测试常量引用两条已有路径变化，另增测试文件；六包及策略保持；两个既有Release产物摘要未变，未重新构建，见`source-review.json`及`artifacts.json` |
| 文档与验证摘要 | 必需文档/支持的内链检查见`docs.log`，本轮命令、日志摘要和实际限制统一在`.cache/package-contract-validation.json` |

本包已完成代码、契约、调用方及证据自查。另一次复核仅覆盖保护核心和事件边界。包契约的第二次评审未完成（服务返回 403）。依工作流记录单人自查及限制，未伪造交叉评审或独立安全审计。

本轮无新的运行行为或缺陷修复，不安排旧生产红测；复用实际使用旅程验证结构整理。没有重跑workspace、真实worker/CLI集成、SDK/Web/Python功能、Release构建、TCP/TLS/浏览器、性能或外部资料研究。源码未改动范围的旧结果只保留原轮次证据；本轮受限自查不解决正式签名/热撤销、恶意文件系统竞态/祖先路径、I/O硬期限、OS隔离或低配资格。无依赖或版本变化，自有版本保持0.1.0。历史64KiB/并发4 worker超时、事件p99 129.5ms失败及M1整体出口继续开放。

## 包目录链接的等价路径

本轮修复最终目录项检查的可复现缺口：symlink_metadata拒绝裸目录链接link，但OS对link/或link/.先跟随目录语法，旧load因而可能接受同一个链接。完整manifest/JS摘要仍须匹配允许名单，能力授权也未绕过；这项修复使目录拒绝规则与实际入口一致，不作为任意代码执行漏洞声明。

load只增加components().as_path()，借用按当前平台规则规整尾部可忽略语法后的原路径，同一个借用用于元数据及后续读取。不创建第二个PathBuf、不canonicalize、不折叠中间`..`，也不新增依赖/线程/状态或逐消息工作。当前Rust1.87本地标准库源码的as_path/trim_right与实际文件系统回归共同核对语义；这不是新第三方选型或官方维护/安全公告审计。项目和SDK继续0.1.0，摘要策略和七个参考包均未修改。

扩展原有真实Unix文件系统旅程，测试总数保持5项：正常包与原快照→链接的裸路径、/、/.、//.//、/./.五种写法均拒绝→真实目录相同写法均可加载→manifest/entry文件链接拒绝→恢复文件后新加载和原快照均保持同一内容。空路径仍不可读取，missing/../仍由OS拒绝，防止词法折叠不存在的组成部分。临时目录及链接由原测试owner回收，没有生产故障注入接口或兼容路径。

旧生产定向红测真实退出101，`.cache/package-directory-red.log`明确记录尾部/实际成功admit，预期package_directory_rejected。之后补入的空路径及missing/../断言属于最终回归补强，不声称旧红运行到了这些新增断言。修复后共享包5项和最终workspace非网络152项功能＋1项文档测试通过，18项net明确过滤、1项独立性能忽略。既有旅程补强不增加测试数，也不重复累加定向结果。

| 当前检查 | 实际结果与日志 |
| --- | --- |
| 共享包 | 5项通过，`.cache/package-directory-tests.log`；all-targets Clippy `-D warnings`通过，`package-directory-target-clippy.log` |
| 工作区 | 非网络152项功能＋1项文档测试通过，`.cache/package-directory-rust.log`；格式、all-targets Clippy及锁定离线Release通过，分别为`package-directory-format.log`、`package-directory-clippy.log`、`package-directory-release.log` |
| Release CLI | 5种目录链接的inspect均退出1并给出package_directory_rejected，真实目录/./. inspect退出0；fixture js/ts及component-fixture js/ts四个真实worker探针退出0；命令/日志见`.cache/package-directory-cli.json` |
| 文档与完整摘要 | 65份Markdown通过，`.cache/package-directory-docs.log`；命令、日志SHA256、源码/产物和未测范围见`.cache/package-directory-validation.json` |

Release宿主为1,808,688字节、SHA256 `001ee534c0df312e935e1be82e77adaeeaf52b8bddeacd30720796d22b9310fa`；事件程序2,105,552字节、SHA256 `53b76cf9f97817e5e509730b56b434d284cb757a28cc9e9e73ec28e106e8251c`。与上轮可用性通知产物相比大小相同、摘要均变化。事件驱动源码摘要`882722c7e4eecda09cf686fc165d3902615c112001ebd4004801f757cd46ad32`，worker基准摘要`a5df3f8cab474f87bad46949266a3a26c0b626c3240297a317e415750d560316`；只调用摘要函数，不执行负载。精确字节/摘要复核七个参考包及原策略保持，不能从产物大小或目录借用推出CPU/RSS/延迟和低配表现。

旧实现上的回归用例复现了问题，修复后通过。复核覆盖标准库路径语义、所有权及两个入口的最终日志。SDK/Web/Python源码未改未重跑，不把旧48项SDK/Web结果计入本轮。真实TCP/TLS/浏览器、性能负载、低配/平台与受限外部资料请求均未运行。当前只验证macOS/Unix尾部语法；祖先链接、`..`受限根解析、metadata/open竞争及Windows（包括verbatim路径）未由此取得资格，正式签名/热撤销/OS隔离仍待后续。目录路径切片执行时契约为Draft，当前评审见上节；M1/F-04、历史worker超时及事件p99 129.5ms失败继续开放。

## 问题与结果

原入口在严格解析 manifest 后仍可执行同名包的另一份 JS，plugin ID、publisher 和能力同意不能绑定实际产物。本轮在安装、批准及执行前加入精确字节允许名单，完整 manifest（含空白、权限与用途）和实际执行 JS 共同决定 SHA-256；TS 校验编译后的 JS。未匹配返回 `package_not_allowed`，不自动加入策略，不以可选扩展为由静默跳过。

当时策略由内置摘要清单维护并编译进宿主，显式允许七个第一方参考产物：probe-js、probe-ts、component-js、component-ts、chat-ts、autoreply-ts、storage-js。更新时先构建并审查实际产物，再显式修改摘要、重建并重启；构建和启动脚本不会更新名单。它们是宿主基础能力合成夹具；storage-js仅用于显式SQLCipher的服务供钥验收，其他包沿原M1范围，不表示业务插件已经实现或开放。

## 职责与所有权

| 模块 | 本轮责任与边界 |
| --- | --- |
| `crates/ekdys-package` | 统一严格策略解析、有界文件读取、摘要准入；返回私有字段的不可变 Package，独占解析后的 manifest 与原 JS，不保留重复 manifest 原文 |
| `apps/ekdys-cli` | CLI 的 probe/fixture/widget-fixture 共用 reference 策略；执行只借用已准入快照，Host 继续独立负责安装、明确同意、启停及调用/提交授权 |
| `apps/ekdys-server` | app 使用同一 loader；Engine 接收共享 Package，删除可自由组合 manifest/source 的旧公开结构；可选扩展准入失败向启动方传播，能力被明确拒绝才允许不启用 |
| `apps/ekdys-server/src/test_support.rs` | 仅 `cfg(test)` 编入，合成测试显式建立测试策略再准入；生产入口没有对应自动信任分支 |
| `crates/ekdys-package/resources/reference-package-allowlist.json` | 唯一参考策略源；事件及 worker 取证脚本的 source digest 均包含它 |

目录/文件检查与读取结束后关闭句柄；仅准入时哈希，不逐事件重读或哈希。没有新增线程、定时器、轮询、运行期策略注册表或旧接口兼容分支。Package 只借出不可变数据，文件之后被替换或删除不会更改已准入快照，新 load 则重新校验。

## 实际验证

旧 CLI loader 运行新增源码替换流程时真实失败，退出 **101**，日志 `.cache/package-host-admission-red.log`：相同 manifest/ID 的变更源码仍能进入宿主。迁移后该流程验证正常快照→修改源码/manifest用途被拒→旧快照不变→恢复原字节→删除目录后快照仍可用→卸载重装后重新批准能力，日志 `.cache/package-host-admission-green.log`。准入成功而能力未批准或已撤销仍拒绝执行。

| 检查与命令 | 实际结果与日志 |
| --- | --- |
| `CARGO_HOME="$PWD/.cache/cargo" cargo test --workspace --locked --offline -- --skip net::tests` | **144 通过、0 失败、18 网络用例过滤、1 独立性能用例忽略**；`.cache/package-allowlist-rust.log`，含真实 worker/组件及保护验证回归，doc-tests 通过 |
| 共享包模块定向测试 | 5 项通过；`.cache/package-allowlist-tests.log`，覆盖正常→替换→拒绝→恢复、文件/编码/符号链接、manifest/JS 精确上限及 +1、严格策略/空名单/重复项/数量和字节上限；固定摘要另由 Python 独立计算核对 |
| Host / event 定向回归 | 34 / 44 项通过；`.cache/package-host-admission-green.log`、`.cache/package-event-admission.log`；event 的18项net::tests明确过滤。这些已包含在144项中，不累加 |
| SDK/Web 逻辑及类型 | 48 项通过、类型检查通过，四个 TS 参考包构建通过；`.cache/package-allowlist-sdk.log`、`.cache/package-allowlist-types.log` |
| Rust 格式、Clippy | workspace fmt 与 all-targets `-D warnings` 通过；`.cache/package-allowlist-format.log`、`.cache/package-allowlist-clippy.log` |
| 锁定离线 workspace Release | 构建通过；`.cache/package-allowlist-release.log`；四个 Release `fixture js\|ts`、`component-fixture js\|ts` 均退出0，日志前缀 `.cache/package-allowlist-probe-` / `component-` |
| Python 取证脚本 | 两个 source digest 脚本编译检查通过；没有运行其网络或性能工作负载，也没有声称 Python 全量通过 |
| 文档 | 64份Markdown的必需文件/支持的链接与锚点检查通过，最终结果见 `.cache/package-allowlist-docs.log` 及验证摘要 |

结构化结果统一保存在 `.cache/package-allowlist-validation.json`。当前144项相对上一切片141项的差异来自共享包测试、事件准入回归和删除入口重复文件测试；计数不是功能或安全完成度。

## 产物与成本证据

本轮复用已锁定 ring 0.17.14 的标准 SHA-256，没有增加第三方版本；Cargo.lock 只补本地 crate 依赖关系。没有在本轮重新取得全依赖官方维护/公告证据，不把复用已有依赖写成已通过最新版本或完整安全准入。自有 Rust 仍禁止 unsafe；ring 自身的 C/汇编与构建脚本边界不因此消失。

| Release 产物 | 字节数 | 相对上一 Host 绑定切片 | SHA-256 |
| --- | --- | --- | --- |
| `ekdys-cli` | 1,808,640 | +17,136 | `f5ef65d44347c07bc1827fac16d96decc2b03dc237c1a1fe4b4a72b1c63b31ef` |
| `ekdys-server` | 2,105,536 | +16,816 | `3a68049091203701a947b32af0885818574ee19b917a76f51b9d2613d2142433` |

事件驱动 source digest 为 `e0ca70e4294778cf8ef78f187dd71713390162e226513caac8a73f83ac7a16ee`，worker 基准为 `47d9e5782f54cd3b88a3fcb64a137b0f0af8e6109818008d2b78f2576b38e5b0`，各自文件集合不同；计算摘要未执行负载。六个包的独立字节/摘要核对在 `.cache/reference-package-artifacts.json`，它是本次证据，不是第二份策略权威。

大小和摘要只标识本轮源码/构建物，不能证明 RSS、CPU、延迟、低配性能或能耗。本轮未执行真实 TCP/TLS、浏览器、standard/stress/soak 或低配真机验证，保持此前执行限制；历史 worker 边界超时和事件129.5ms尾延迟失败继续开放。

## 审查与剩余边界

共享模块的回归覆盖 Host 与事件入口迁移、操作顺序及边界。复核未发现阻断问题。该评审属于项目内部复核。

上述历史验证中，允许名单只证明字节与受信参考相同，祖先目录替换、普通文件并发修改、worker／宿主完整性、正式分发及完整OS沙箱未取得资格。后续目录固定、撤销及部署规则按[当前包契约](../../contracts/host/package-admission.md)核对，当前M1／M2有限验收和产品存储范围按[进度](../progress.md#当前结论与下一步)判断，不由本页2026-11-04结果推导。
