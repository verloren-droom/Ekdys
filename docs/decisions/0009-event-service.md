# ADR-0009：独立第一方加密事件服务

状态为 Accepted，适用于 M1 事件服务和合成数据验证。日期为 2026-11-02。 [参考验证计划](../development/roadmap.md#第一方事件通路)

网络宿主保持独立workspace包`ekdys-server`。本决定初始阶段的CLI不含网络依赖；当前CLI与server通过共享`ekdys-peer`消费认证传输，通过`ekdys-app`复用原Engine，应用crate不相互依赖，具体职责以[当前架构](../architecture/overview.md#当前已创建的实现位置)为准。actor持有Engine及连接表，Host拥有授权，Engine拥有已接受状态、修订和扩展投递；连接owner拥有TLS／WSS。第一方TS合成应用维护聊天领域模型，扩展插件通过公开声明调用，合成资料不属于正式聊天交付。沿用短命 worker，不引入永久 VM、池或大型 Web 框架。具体数值、权限、版本与失败语义分别见 [会话契约](../contracts/host/event-sessions.md)、[事件契约](../contracts/host/events.md) 和 [应用契约](../../tests/fixtures/plugins/chat-ts/README.md)，避免复制第二套定义。

选择 rustls 0.23.46（仅 std/ring，无 TLS 1.2 特性）、tungstenite 0.30.0（仅握手）、httparse 1.10.1（有限固定 HTTP 路由）与 subtle 2.6.1（秘密恒时比较，已在 rustls 依赖树）。不用自研 TLS 或 WebSocket。pki-types 已提供 PEM 解析，避免加入已归档的 rustls-pemfile。WebSocket 规范所需 SHA-1 只计算握手挑战响应，不作为保密或身份认证算法；安全认证由 TLS 与受控会话承担。

2026-11-02 实际读取 crates.io 元数据与上游 GitHub：rustls/tungstenite/httparse 仓库未归档，版本未撤回；已选版本直接依赖的 Rust 最低版本分别 1.71/1.85，实际工作区 Rust 1.87 已编译。许可证 rustls 为 Apache-2.0 OR ISC OR MIT；tungstenite/httparse 为 MIT OR Apache-2.0；subtle 为 BSD-3-Clause。ring 0.17.14 为 Apache-2.0 AND ISC。完整传递版本固定于 Cargo.lock；原宿主 release 体积与新增网络产物实测登记于 [实现与验证记录](../development/m1/events.md)。构建工具和验证浏览器版本只证明开发环境，不自动成为生产支持范围。

核查上游公开安全公告：rustls 的 GHSA-c8m5-c952-6cm4、GHSA-h2v8-394m-p7vv、GHSA-w44r-93j7-qv28 修复门槛为 0.23.46；GHSA-vp88-798v-h67f 列出 0.23.44/0.23.45。lock 中 rustls-webpki 0.103.16 高于 GHSA-82j2-j2ch-gfr8 的 0.103.13 修复门槛。tungstenite/httparse 当次上游公告 API 返回空列表。这是有限来源核查，不是全传递依赖审计或无漏洞证明。

来源：[rustls](https://github.com/rustls/rustls)、[安全公告](https://github.com/rustls/rustls/security/advisories)、[webpki 公告](https://github.com/rustls/webpki/security/advisories)、[tungstenite](https://github.com/snapview/tungstenite-rs)、[httparse](https://github.com/seanmonstar/httparse)、[已归档 pemfile](https://github.com/rustls/pemfile)、[subtle 元数据](https://crates.io/crates/subtle/2.6.1)。核查事实随时间可能变化，升级/发布前重新验证。

本决定的初始验证仅运行审阅过的第一方处理器与合成数据。后续账号、密钥管理、加密持久化及所选Linux计算隔离已有独立实现和证据，当前范围与剩余出口统一见[进度](../development/progress.md)，不把本记录的初始缺口当作当前全部待办。E2EE、完整安装客户端及正式聊天可靠性仍须各自验收；传输加密不替代这些边界。

根据首轮实测的常规/持续 `stale_revision`，本轮在 Draft 中区分展示修订与输入声明修订：保留 view1 的严格前提，由应用显式选择 view2 表达独立追加，网络封套升 version2，全部调用方同批更新。未选择忽略所有旧修订或自动换号重试；前者会破坏依赖视图的操作，后者会重放结果未知的副作用。补充最小有界队列观测及有界重连发生器以取得实际积压/持续过载证据，容量和现有接入保护保持。具体规则仍只维护在事件契约，实测结果见实现与验证记录；不因此引入常驻 worker 或宣布 EV-05 全部门槛通过。
