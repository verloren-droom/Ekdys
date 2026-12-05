# ADR-0006：Rust 宿主与脚本运行时

状态：Accepted，采用当前 Rust 工作区、rquickjs 适配与 TS/JS 开发工具；M1 的验收限于已验证的本机第一方参考组合。
日期为 2026-11-01。 [实现与验证记录](../development/m1/local-host.md)

## 决定与边界

项目采用 Rust workspace，平台中立核心、JS 适配与本地宿主 CLI 分开。最初的 TS/JS 探针使用同步合成数据，验证 manifest → 明确授权 → 启用 → 调用/结果提交 → 撤销/失效；无聊天业务、网络、持久化或系统设备能力。相关 [开发契约](../contracts/host/plugin-host.md) 已完成受限范围评审为 Reviewed，依据见 [评审记录](../development/m1/local-host.md#契约交叉评审)，尚未发布公共 API。

当前嵌入式 JS 后端使用 rquickjs，每次调用新建 VM，全局状态随调用结束而释放。普通调用同步返回；[交互式客户端调用](../contracts/host/worker.md#交互式客户端计算)允许在同一 VM 内发起一次受限的对端请求并继续执行。插件无法在运行时加载模块，热升级仍待验证。操作系统隔离与第三方插件准入由宿主单独控制。

2026-11-30 补充：插件包用固定的 `entry` 文件名标明语言。受信 worker 负责按入口选择已编入的执行后端。`ekdys-runtime` 定义 `Backend` 和单次 `Invocation`；具体引擎负责执行期间的内存、栈、时限与语言语义。当前 `quickjs` 是 worker 的默认 Cargo feature；运行 `cargo build --locked --offline -p ekdys-worker --no-default-features` 可构建无引擎 worker。增加替代引擎时实现相同的后端函数，并在 worker 中为对应语言接线。无相应后端的调用返回 `runtime_backend_unavailable`。Lua 入口现仅供交付和完整性校验。兼容的 npm 库可在开发时合入 JS，运行时能力取决于已验证的 worker 后端。

当前 CLI 的脚本执行已接入独立 worker，进程监督、有界本地通道及回收取舍由 [ADR-0007](0007-worker-process.md) 维护；核心授权和本 ADR 的依赖边界继续适用。

| 依赖 | 本轮锁定 | 用途与代价 |
| --- | --- | --- |
| Rust / Cargo | 当前固定1.99.1，workspace MSRV1.99 / edition2024；本机适用回归已通过 | 2026-11-05 确定跟随 Rust 官方稳定版的选型原则；安装／显式执行及实际验证范围见[工具链记录](../development/m1/rust-toolchain.md)。原1.87.0结果保留其历史范围，不代表本次通过或正式平台支持 |
| `rquickjs` / core / sys | 0.14.0，默认特性关闭 | 嵌入式 JS，包含原生 C 编译与引擎更新成本；不启用 loader/futures/parallel/allocator/rust-alloc |
| `serde` | 1.0.229 | 类型化 manifest/action，拒绝未知/重复字段；派生宏仅构建期使用 |
| `serde_json` | 1.0.154，启用 `float_roundtrip` | 精确浮点解析及跨语言样例；使用 serde visitor 校验重复键/深度/数值，不自建 JSON 语法解析器 |
| TypeScript | 7.0.2 | 仅开发编译器与平台构建包，SDK 运行时零依赖，生产宿主不携带它 |

根 Cargo.lock 与 SDK package-lock.json 固定全部直接/传递依赖与完整性；Cargo 原生构建脚本属于受信工具链，不向插件开放。npm 安装禁用生命周期脚本；TypeScript 的平台编译包通过锁定的 optional dependency 安装。许可证以本轮锁定包为准（rquickjs MIT、serde MIT/Apache-2.0、serde_json MIT/Apache-2.0、TypeScript Apache-2.0），发布前仍需生成完整产物清单和审查传递项。

## 来源与核对

2026-11-01 已联网核对官方 [rquickjs sparse index](https://index.crates.io/rq/ui/rquickjs)、[文档/特性](https://docs.rs/crate/rquickjs/0.14.0)、[serde 索引](https://index.crates.io/se/rd/serde)、[serde_json 索引](https://index.crates.io/se/rd/serde_json) 与 [TypeScript 注册元数据](https://registry.npmjs.org/typescript/7.0.2)。所选包是查询时非撤回稳定版本；索引/源码核对不等于漏洞审计或零已知风险证明。未完成 RustSec/npm 全量安全审计、供应链独立评估或生产支持资格。

实际源码显示 rquickjs 的 allocator/rust-alloc 特性会改变 `set_memory_limit` 行为；本轮关闭，后续特性/版本变更必须重新验证。VM 堆预算不等于进程 RSS，合作式中断不等于原生操作的抢占式硬时限，具体限制在实现与验证记录中维护。

## 替代项与退出

完整 Node 会增加运行时与宿主接口范围，超出当前所需的同步脚本执行边界；纯 Rust JS 引擎等候选仍可在后续比较，不因首次探针成功而排除。若引擎在隔离、资源、兼容或成本上不达标，替换 worker 中的 `ekdys-runtime-quickjs` 适配，保留核心授权契约与共用样例。Rust 本轮用于核心实现，不代表原生 UI、FFI/Wasm、存储、TLS 和其他平台已选型。

下一门槛是实际部署与隔离、身份/密钥/加密存储、客户端组件交付与原生/Web 绑定的组合证据，再把相关正式契约评审至 Reviewed；这些条件尚未由本 ADR 满足。
