# 实施进度

更新于 2026-12-20。当前重点是插件运行、客户端和统一账号（M3／M4）。[路线图](roadmap.md)列出各阶段的验收条件，[平台矩阵](../clients/platforms.md)列出可用功能和实机覆盖范围。

## 当前结论与下一步

| 范围 | 已完成 | 下一步 |
| --- | --- | --- |
| 客户端 | [主题](../../apps/ekdys-client/themes/README.md)可在客户端编辑，按窗口宽度、明暗和高对比度自动适配。内置音视频播放。 | 在各端实测文件选择、辅助功能、播放和退出时的资源回收。 |
| 插件与 SDK | [SDK](../../sdk/ts/README.md)、客户端和第一方插件共用语言目录约定。插件图标按需读取。Linux 参考环境已验证执行隔离和资源上限。 | 验证其他运行环境的隔离、升级恢复和后台任务。macOS 仍限已核准的第一方插件。 |
| 服务端 | [部署向导](private-setup.md)支持创建管理员和配置邮件。普通账号和管理员入口已接入五端。 | 在独立部署中验证真实邮件收件、激活后进入聊天以及更新账号目录后的重启。 |
| 性能 | macOS ARM64 同机私网 TLS 测量完成 600 次消息交付和 1,200 次 Ping，部分消息超过 25 毫秒。 | 按[相同负载](verification.md#局域网会话测量)对照调度与进程启动耗时。严格延迟目标尚未通过。 |

### 已发布版本

[v0.1.1](https://github.com/verloren-droom/Ekdys/releases/tag/v0.1.1) 的四份发布共 17 个附件由 [`d49e8db`](https://github.com/verloren-droom/Ekdys/commit/d49e8db4406282dd1024cd5e395377c9e3cd3547) 构建，保留原 Git 标签。通过发布接口和公开下载核对了大小及 SHA-256。主题编辑器属于[未发布改动](../../CHANGELOG.md#未发布)。

Android ARM64 使用原发行证书，macOS ARM64 使用临时签名，iOS ARM64、Windows x64 和 Linux x64 为未签名构建。[五端构建](https://github.com/verloren-droom/Ekdys/actions/runs/50577335166) · [Android 签名](https://github.com/verloren-droom/Ekdys/actions/runs/50578145122)

## 剩余交付出口

| 范围 | 待验事项 |
| --- | --- |
| 客户端与聊天 | 两个独立安装端的私聊与群聊、跨设备重连、后台通知、媒体交付和故障恢复。详见[聊天验收](../../plugins/chat-ts/docs/protocol.md#首轮验收)。 |
| 隔离与资源 | 在实际 NAS、低配设备和其他目标系统上验证整进程资源、持续负载、服务端媒体隔离和回收。已有[Linux 参考测量](history/performance.md#linux参考组合与回复背压修复)限于指定内核、架构及虚拟机。 |
| 身份与恢复 | 独立保管密钥、唯一激活、旧副本处置、系统凭据和防回滚。所需环境见[外部输入](external-inputs.md)。 |
| 分发 | 按[发布渠道](updates.md)完成正式签名、公证、安装、升级、迁移和恢复。iOS 本地第三方插件的[宿主与分发方式](../clients/ios-distribution.md)待确定。 |
| 后续功能 | AI Agent 的本机命令执行、流式回执与工具授权待验。远程控制（M8）暂缓。 |

### P2P剩余闭合点

macOS 和 Linux 参考环境已验证 CLI 直连、配对、授权撤销、插件异步执行及恢复。跨设备、网络切换、移动端生命周期和图形入口待验。并发计划曾两次在同一异步流程失败，后续定向通过，根因仍待查。[直连契约](../contracts/host/peer-connections.md) · [失败记录](history/server.md#p2p交互执行的错误溯源)

## M2交付单元状态

[M1](m1/closeout.md) 和 [M2](m2/closeout.md) 完成本机第一方参考验收。M2-1 覆盖身份、授权、加密存储和恢复，M2-2 覆盖受控数据、持久事件与任务。原生 SQLCipher 八阶段检查曾超时，`612e6d8` 的[完整复验](https://github.com/verloren-droom/Ekdys/actions/runs/50477124797)耗时 130.052 秒，预算 270 秒。初始化偶发超时仍在观察。

[近期验证](history/clients.md#主题与平台适配2026-12-20) · [历史记录](history/README.md) · [性能诊断](history/server.md#worker入口前长尾与重定位格式对照) · [安全复核](security-review-20261119.md)
