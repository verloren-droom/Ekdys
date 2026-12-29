# 受信客户端的异步P2P装配

[peer.mjs](peer.mjs)把公开SDK的`PeerExchange`接到真实Rust CLI。它是可选Node参考装配，当前验证Node.js 24.22.2及macOS回环；不加载或隔离插件，不是原生安装运行时。CLI不依赖或自动启动Node；同步worker仍使用原独立进程和同步VM。正式设备／账号、GUI及其他平台按[当前进度](../../../docs/development/progress.md)验收。

宿主在调用前完成自身进程／秘密保护，包括禁用并核验core dump、原生凭据及真实插件上下文的选择；只把返回的`exchange`交给该上下文。Node不能作为不可信插件沙箱，插件不得接触本模块、CLI参数、材料、配对根、批准回调或进程能力。受信装配身份不从插件自报字段学习。

本模块从实际模块位置读取`../../../sdk/ts/dist/ekdys-sdk.js`。分发时保持目录结构，带上同目录的 SDK 运行模块。CLI路径和包目录必须由受信调用方显式提供绝对路径，不搜索PATH、编译时源码目录或自动下载。正式安装布局属于后续安装事务，不要求复制整个仓库。

```js
import { createPeerBinding } from "./peer.mjs";
import { peers } from "../../../sdk/ts/dist/ekdys-sdk.js";

// trustedSelection来自宿主自身的当前选择。精确包/对端/CRL摘要须独立确认。
// 包含cli、packageDir、plugin、packageSha256、mode、address、serverName、
// peerSha256、crlSha256、scope，以及material或record（二选一）。
const binding = createPeerBinding({
  ...trustedSelection,
  approve: description => trustedConsentUi.confirm(description),
  onReady: value => trustedConnectionUi.ready(value),
});
try {
  const { mode, peerSha256, scope } = trustedSelection;
  const peer = peers.bind(binding.exchange);
  const received = await peer.exchange({ mode, peerSha256, scope, data, signal });
  // 交换成功不代表远端业务已提交。调用方负责清理接收到的字节。
  try {
    await consume(received);
  } finally {
    received.fill(0);
  }
} finally {
  await binding.close();
}
```

`material`为`{roots,crls,chain,key}`的Uint8Array，限额分别为65536、65536、32768、16384字节；CRL摘要另核对。`record`为`{path,profile,sha256,key}`，路径明确，profile及当前密文摘要独立保管，key为32B非零根。材料经匿名通道交付CLI，不进入argv、环境、URL或日志。原始调用方副本由其自身清理；适配器的独立Buffer在结束／关闭时清零，JS字符串和系统／库内部副本不保证擦除。

每个绑定只派发一次。错对端／用途在派发前拒绝，不消耗原绑定；实际调用、拒绝、取消及失败后均须重新选择并构造绑定，不自动重试。`approve`只接收不可变的实际描述；只有字面量true才批准，缺失回调返回`interaction_required`。回调不得由插件、远端输入或自动默认值代替。取消／关闭／超时后的迟到true不能批准原操作。

`timeoutMs`允许1–15000ms，只能收紧总期限。取消停止通道并等待直接CLI终态；原安全检查、加密、CRL、Host批准和结果未知规则全部保留。CLI成功、完整结果、输出EOF及成功退出缺一不可；尾随／截断／超限、非零退出、取消或丢失回执均不能当作成功。`close()`用于未使用和活动绑定的显式回收，SDK停止等待本身不证明进程已退出。

空闲绑定没有子进程／网络／计时器；活动绑定只创建一个直接CLI进程、一个固定69696B输出缓冲及原有有界材料／请求缓冲，不创建worker、连接池、后台队列或自动外联。该分配上限不等于整进程RSS资格；低配、移动端后台及实际网络仍须实测。

配对管理由受信CLI的pair／update／revoke入口完成；更新后须以独立保管的新密文摘要构造新绑定，旧绑定不能自动换证书或重放请求。该装配不提供配对管理权限给插件。

设备模式仅用于record配置：受信调用方独立传入`device:{publicKey,certificateRevision}`，修订为1至u64::MAX的规范十进制字符串。装配快照该期待值，批准前精确核对实际device对象，并递归冻结批准描述；缺少期待值不自动信任响应中的设备。原证书模式保持device:null。独立设备密钥的证书签名、同记录防降级／换key／修订回退由Rust验证；设备签名私钥不进入本装配，完整格式及pair-device／update-device入口见[P2P契约](../../../docs/contracts/host/peer-connections.md#设备公钥与证书连续性)。

真实 SDK、CLI 和 TLS 旅程覆盖配对更新、撤销及设备轮换。合成 CLI 的测试覆盖批准前的元数据篡改、损坏或超长回执、非零退出、迟到批准及进程回收。 [对等连接测试](../tests/peers.rs) · [配对测试](../tests/peers/record.rs) · [协议故障测试](../tests/peers/binding.test.mjs)
