# M1 组件状态与动作验证记录

历史术语说明：本记录当时称“组件”的状态／视图／动作对象，当前统一称[控件](../../contracts/host/widgets.md)；下列历史命令、符号与验证结果保留原名，不指媒体等可选原生组件。

记录起始日期：2026-11-03。当前里程碑状态统一见[进度](../progress.md)。本文切片状态：本地第一方组件及本轮快照读取授权切片完成适用检查，受限契约修订2已交叉复核，正文的历史验证保持各自执行日期与身份。行为见 [组件实现契约](../../contracts/host/widgets.md)，取舍见 [ADR-0008](../../decisions/0008-declarative-widgets.md)。本组件增量检查、源码/产物及未测范围见 [快照读取授权](#快照读取授权)；当前workspace检查统一见 [进度台账](../history/evidence.md#当前证据与未验证)，后续表内与性能数据保持各自版本范围，实际里程碑状态见 [进度](../progress.md)。

## 实现范围

`apps/ekdys-cli/src/host/widget.rs` 提供有界组件快照、修订号、代次/授权锚点及不可克隆动作票据；核心借用校验复用原 `finish_call` 的验证逻辑。组件 session 保留已接受状态，每轮计算仍在独立 worker/fresh VM，错误不替换先前状态。

TS SDK与Rust按同一组原始JSON样例校验；TS/直接JS合成组件提供初始化、递增和重置。CLI的`widget-fixture PACKAGE_DIR`显式读取已准入的合成组件目录，再经授权→worker→action复核执行闭环；CLI、真实组件集成与授权性能场景共用`apps/ekdys-cli/src/host/action.rs`，由同一生产入口独立校验有界JSON与最终票据，验证同视图旧动作和撤权后的拒绝。无运行期源码路径依赖，没有实际UI、下载目录、网络、持久化、事件订阅或客户端执行支持。下文旧产物的js/ts选择器命令属于当时版本，不能作为当前接口的重现命令。

## 重现

```sh
python3 -m scripts.checks.workspace
python3 -m scripts.benchmarks.execution --workload widget --profile standard --repeat 3
python3 -m scripts.benchmarks.execution --workload widget --profile stress
python3 -m scripts.benchmarks.execution --workload widget --profile soak
```

统一功能入口先构建 SDK/TS 示例，再执行 Rust 集成测试；生成的 TS JS 和构建缓存均忽略提交。性能测试与功能测试分开运行，资源采样限制沿用 [性能基线](performance.md)。

## 功能与所有权验证

2026-11-02 在当前 macOS ARM64、Rust/Cargo 1.87.0、Node 20.17.0/npm 10.8.2 和 Python 3.13 开发环境执行统一入口，退出码 0；工具版本仅为实测记录，不是生产推荐或客户端支持声明。

| 检查 | 实际结果 |
| --- | --- |
| Rust 组件功能测试 | 组件单元 10 项、真实 worker 集成 7 项通过；完整 workspace 与 doc-tests 结果见 [事件记录](events.md) |
| SDK | 组件 5 项及类型检查通过；45 组组件原始 JSON 与 Rust 共用，完整 SDK 计数见 [事件记录](events.md) |
| 实际组件 | TS/直接 JS 经过真实 worker 连续 64 轮递增并重置，状态/视图一致；CLI 两语言探针通过 |
| 工具/静态检查 | 真实进程组清理 8 项 Python 回归、workspace 格式/全 targets Clippy（`-D warnings`）及 58 份 Markdown 检查通过；SDK、Python 与 workspace 的统一完整计数见 [事件记录](events.md) |
| Release | 2026-11-02 组件切片的宿主为1,774,992字节；包准入切片为1,808,640字节。本轮读取授权后为1,808,688字节，当前检查与摘要见[快照读取授权](#快照读取授权)。不含SDK、开发工具、独立验证或后续正式UI/存储；组件性能尚未重测 |

旧修订、同视图多动作、未知动作、跨会话/Host/插件及停用重启、授权修订、卸载重装均验证拒绝；拒绝发生于进入 worker 前。异常、VM 超时、能力改写、非法快照后保留既有状态，新动作可以恢复。修订耗尽、精确文本/JSON 边界及状态数字重新编码后输入超限均有回归；超限分支不启动执行。借用校验的授权到期依据核心确定性期限测试与同一校验实现，未增加组件短 sleep 到期验证。

新增跨调用流程使用当前计数组件源码和真实 worker：递增后完成计算但阻塞返回，由生产 VM 期限拒绝；核对完整 state/view/actions/revision 未变后继续递增和重置。撤权再重新批准仍不能复活旧会话及动作，新挂载会话独立继续。该流程通过既有 Host 与组件入口实现，没有新增生产测试后门。

动作只保留有界标识、调用票据和 `Arc<()>` 身份标记；弱引用回归验证 session drop 不被待用动作保活，最终动作释放后标记释放。没有 VM/Host/Session 的循环引用或新增线程/常驻资源。独立代理只读核对未发现本轮阻断问题；这不是专业安全审计或长期零泄漏证明。SDK 组件使用独立子入口，依赖方向保持组件→基础校验，避免 ESM 循环。

## 快照读取授权

2026-11-03 整理组件代码时发现，动作创建/提交复核Host授权，但原 `snapshot()` 无需Host，撤权或停用后仍可新借出已接受的state/view。现改为 `snapshot<'a>(&'a self, host: &'a Host) -> Result<&'a Snapshot, &'static str>`，复用唯一挂载票据及核心validate_call；删除旧getter，同批迁移CLI、真实worker测试及性能调用方。返回引用同时借用Host和Session，不复制快照、不新发票据；授权错误直接传播，不能映射为序列化错误或默认视图。

组件生产代码与内部测试已分开，测试移到 `apps/ekdys-cli/src/host/widget/tests.rs`；外部两处重复生命周期流程合并为一条，保留任意授权修订仍使旧会话失效的独有分支。失效后原状态保留通过模块内私有字段检查，不增加unchecked生产读取接口；公开调用方只观察明确拒绝和重新挂载恢复。没有新增依赖、线程、轮询、权限状态或兼容层，线格式及TS SDK不变。

### 真实红绿与适用检查

旧接口实际运行新增真实worker旅程：正常挂载→递增→读取count1→Host撤权并已拒绝新调用→旧getter仍新交付快照，断言失败，退出 **101**，日志 `.cache/component-snapshot-red.log`。红阶段测试适配器只将原getter成功交付序列化为Result，没有伪造Host授权或改生产实现。修复后同一旅程扩展覆盖：跨Host拒绝但原Host可读；撤权、停用、卸载后拒绝新读及新挂载；重新批准/启用/同ID重装后旧会话和动作仍拒绝，新会话重新挂载后正常动作/读取。任意重新Allow即使当前Host仍授权，也不能复活旧会话。调用方早先合法复制的Value仍存在，不声明撤权可以收回内容。

| 检查 | 实际结果与证据 |
| --- | --- |
| workspace锁定离线非网络回归 | `CARGO_HOME="$PWD/.cache/cargo" cargo test --workspace --locked --offline -- --skip net::tests` 退出0；**144项功能测试＋1项编译失败文档测试通过**，0失败、18项net::tests过滤、1项独立性能忽略；`.cache/component-snapshot-rust.log` |
| 组件真实worker目标 | 合并后7项通过，已包含于144项中；`.cache/component-snapshot-green.log`，原组件10项单元测试仍在workspace执行 |
| 共同借用约束 | rustdoc `compile_fail,E0502`验证：还要使用快照引用时，不能经同一Host的可变借用停用插件；已包含于上述1项文档测试 |
| Rust静态与构建 | workspace格式、all-targets Clippy `-D warnings`、锁定离线workspace Release及Release性能目标`--no-run`编译通过；日志前缀`.cache/component-snapshot-`的`format`、`clippy`、`release`、`performance-build` |
| 实际Release组件入口 | `target/release/ekdys-cli component-fixture js`及`ts`均退出0；`.cache/component-snapshot-probe-js.log`、`component-snapshot-probe-ts.log` |
| 文档 | 64份Markdown必需文件/支持的本地链接与锚点检查通过，见`.cache/component-snapshot-docs.log`，完整检查及摘要见`.cache/component-snapshot-validation.json` |

SDK/Web、Python源码及策略/参考包字节未改，本轮未重跑SDK或Python全量；48项SDK/Web逻辑证据属于 [包准入切片](package-admission.md)。授权自然到期复用核心确定性过期测试及同一validate_call链，没有增加短sleep、生产时钟钩子或声称单独组件真实TTL旅程。共同借用限制显式管理变更，不冻结自然时间：检查仅发生于取得引用时，TTL可在借用期间到期，已交付内容不可追溯收回。后续渲染/发送等敏感操作须在各自提交点复核，当前实现没有相应平台接口。

### 产物、复核与限制

环境仍为macOS ARM64、Rust/Cargo1.87.0，工具版本是实测记录，不代表生产推荐。当前宿主Release为 **1,808,688字节**、SHA256 `44c104ba53d7dcfbcf26be9572785e05e3e48d606f3b61b3974d47ed722d5881`，比包准入切片增加48字节；事件程序为 **2,105,536字节**、SHA256 `3a68049091203701a947b32af0885818574ee19b917a76f51b9d2613d2142433`。体积不等于运行成本。

事件驱动source SHA256为 `959892f76689407fedbbb038d75bf573e0782f04618dd25b856ebf300efc5619`，worker基准为 `a11a136c3f8415929e2d70d70e7175979ab9c0147f439eec54395f2964c2636c`；文件集合不同，计算摘要不运行负载。评审覆盖 Host 校验、错误语义、资源生命周期、全部调用方及合并后的测试。修订 2 在该范围内登记为 Reviewed。代理属于同一协作任务，不是独立安全审计。

本轮没有新增第三方版本或重新取得官方依赖维护/公告全量证据；没有运行真实TCP/TLS、浏览器、standard/stress/soak或低配真机。历史worker超时、事件129.5ms尾延迟失败继续开放，正式身份、持久存储/供钥恢复、OS隔离及平台支持仍未验收。

## 性能与持续状态

最终命名统一后的代码分别以 `--workload component --profile standard|stress|soak --repeat 1` 在上述 M1 Pro/16 GiB 开发机串行重测，三轮均退出 0、`failure=null`。每个负载线程使用独立 Host 和单个组件会话，挂载一次后持续执行；每个动作核对完整状态/视图和修订。该测试没有共享控制面的争用或生产调度器，不作为真实低配设备或长稳验收。

| 2026-11-02 standard 负载 | 实测结果 |
| --- | --- |
| 1/4/8 并发闭环 | 32/128/256 次全部成功，202.2 / 759.0 / 1,184.0 次有效动作/秒；8 并发 p99 10.20ms |
| 固定到达 100 次/秒、3 秒 | 300/300 成功，约 99.3 次/秒，计划到达至结果 p99 10.20ms |
| 固定到达 1,000 次/秒、3 秒 | 3,000 次计划、2,980 次成功、20 次准入拒绝，约 985.6 次/秒；p99 8.91ms |
| 后续动作继续执行 | 32/32 成功，200.5 次/秒 |

stress 的 16/32 并发闭环分别成功 512/1,024 次，有效动作吞吐约 1,088.8 / 1,195.4 次/秒，p99 为 68.61 / 88.17ms。固定到达 1,000/s×3s 的 3,000 次计划中，2,976 次成功、24 次准入拒绝，约 984.3 次/秒，计划至结果 p99 9.19ms；5,000/s×3s 的 15,000 次计划中，3,913 次成功、11,087 次准入拒绝，约 1,293.3 次/秒，p99 11.02ms。随后新动作 32/32 成功。两组固定到达负载的准入上限均为八个在途操作，满载不排队；这两个计划速率不能写成实际成功吞吐。

soak 保持 100/s×60s、最多八个在途操作，6,000/6,000 次成功，准入拒绝为 0，有效吞吐约 100.0 次/秒；计划至结果 p99 13.89ms、最大 78.08ms。三轮全部已启动调用的 `unexpected_errors`、`timeout_errors`、`worker_timeouts`、`vm_timeouts` 均为 0，所有已启动终态均为成功。standard/soak 的非预期超时现在必须使检查失败，只有 stress 的适用场景允许按超时容量损失单列；本轮没有用该例外豁免错误。

发生器迟到也完整保留：standard 1,000/s 迟到 30 次（阈值 1ms）、最大 5.00ms；stress 1,000/s 与 5,000/s 分别迟到 13 / 6,564 次（阈值 1 / 0.2ms）、最大 4.99 / 4.05ms；soak 迟到 15 次（阈值 10ms）、最大 50.06ms。准入拒绝单列为容量损失，不采集其延迟，也不计为成功；表中 p99 仅基于已启动操作，不能代表全部计划项。Host 初始化及会话挂载计入 wall/goodput 分母，单动作 latency 不包含初始化；开放环从计划到达时刻计时。`input_bytes` 是初始挂载输入，不能解读为后续状态始终等大；单并发样本仅 32 次，不据此声明可靠 p99，较大样本达到程序分辨率门槛也不等同统计置信保证。

| 资源采样 | standard | stress | soak |
| --- | --- | --- | --- |
| 可见父/子进程树 RSS 峰值 | 7,888KiB | 20,848KiB | 7,968KiB |
| 样本数 / 采样错误 | 26 / 0 | 28 / 0 | 218 / 0 |
| waited-child CPU user/system | 6.814 / 6.102s | 15.655 / 14.140s | 12.332 / 13.927s |

采样器名义间隔为 250ms，RSS 汇总可能重复计算共享页，也可能漏掉短命 worker；CPU 为已等待子进程的 OS 累计值，包含采样器。soak 父进程前/后五个样本的 RSS 中位数为 3,328 / 3,872KiB；这一分钟的样本不能证明长期内存稳定或零泄漏。采样值不是内存配额，不据单轮测量宣称吞吐收益，也不把本地组件负载套用为独立事件/真实业务预算。

该组件性能切片报告均在 `.cache/performance/`：

- `20261102T143138484301Z-component-standard.json`
- `20261102T143146615236Z-component-stress.json`
- `20261102T143247102296Z-component-soak.json`

三份 source SHA256 均为 `ec6a465cc63499bca958cf0a056712cf96ea9118ed7d6fda3d0cd1191217f8f2`；来源摘要、延迟和资源样本均忽略提交。没有放宽期限、授权或既有预算。独立 worker 原先一次未定位边界超时记于 [性能记录](performance.md#非预期超时与有限复核)，仍为未解决问题；事件常规初测 p99 超预算的历史失败继续见 [事件记录](events.md)。组件本轮通过不构成这两项失败已修复的证据。

## 契约交叉评审

2026-11-03，对照组件提供方、调用方、SDK、共享样例和已有操作链修订并复核契约。补齐非空 event 的精确对象形状及受信适配器责任后，该受限开发契约登记为 Reviewed；没有修改生产代码或重跑测试。源码/产物摘要与既有验证的对应关系见 [基础评审记录](local-host.md#契约交叉评审)。

| 评审项 | 实际范围与结论 |
| --- | --- |
| 提供方与调用方 | `WidgetSession`/`WidgetSnapshot`、既有 Host/action/worker 边界；调用方为 CLI `widget-fixture PACKAGE_DIR`、实际组件集成与性能场景、SDK 的 `parseWidgetSnapshot` 校验器及示例 |
| 发现与处置 | 初始化仍为 state/event 均 null；动作输入明确为 `event:{action:<已显示ID>}`，顶层固定三字段。受信 evaluate 负责 worker/预算/echo action 授权，组件独立负责快照、新鲜度和最终状态替换 |
| 提交及所有权 | 候选快照、预算、锚点和票据全部通过后，原子替换完整 state/view/revision；失败保留旧快照，旧修订及跨会话/Host/插件票据拒绝。动作不保活 Session/Host/VM，受信调用方管理实例数量和生命周期 |
| 测试核对 | Rust/TS 共用 45 组原始 JSON、真实 TS/JS worker 连续 64 轮/重置，以及计算后超时→完整保态→继续动作→撤权→新挂载恢复；本轮核对测试内容，未把每轮操作重复计为独立用例 |

授权到期复用核心确定性校验测试，没有组件短 sleep 到期验证；控制面仍串行，没有共享控制面并发证明。Reviewed 不包含原生/Web 渲染、客户端脚本执行/分发、持久化、异步订阅、完整 OS 沙箱、低配设备容量、生产 SDK 冻结或独立安全审计。既有性能失败保持未关闭，不由本次语义审查代替实测。

## 剩余门槛

- 实际原生/Web 渲染、客户端领域组件交付/离线更新、身份/密钥可见性与平台隔离仍未验证；不关闭整个 F-01/F-02 或声明客户端支持。
- 当前只有串行控制面及多独立会话的本地计算，没有共享控制面并发、通用事件订阅、长连接、持久状态、重连/升级恢复或真实业务 ACK；短时状态推进不代表长时业务验收。
- JS 仍 fresh VM，状态存于受信 Rust 会话；每调用进程成本和有界状态模型已有测量，是否复用执行实例须待业务预算，暂不增加池化。
- 正式 OS 权限沙箱、安全评估、生产长稳和业务吞吐仍待完成。本阶段的依据限于宿主组件。
