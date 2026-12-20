# 历史实施与验证记录

按主题查阅各批次的原始命令、日期、测量结果和失败记录。文中的 `.cache/` 路径相对于仓库根目录。当前支持范围和待办见[实施进度](../progress.md)。

| 分册 | 内容 |
| --- | --- |
| [客户端、账号与聊天](clients.md) | Flutter 布局、原生适配、插件使用流程和早期客户端选型 |
| [服务端、媒体与发布](server.md) | 服务装配、邮件、SQLCipher 构建、媒体预览和发布流程 |
| [账号、设备与对端连接](accounts-peers.md) | 配对、设备生命周期、P2P、账号激活和授权 |
| [执行性能与调度](performance.md) | 固定负载、尾延迟、队列唤醒与平台对照 |
| [隔离、授权与进程回收](isolation.md) | worker 隔离、管理请求、撤销、取消与资源回收 |
| [插件宿主、包与 SDK](host.md) | 包校验、执行器、SDK 组合和 M3 参考环境 |
| [里程碑验证证据](evidence.md) | 按证据标识查询环境、负载、结果与未验证项 |

## 2026 年 11 月底至 12 月的验证记录

[原始台账](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md)保留了当时的命令、计数、失败、复验与未验证范围。下表按主题定位到对应记录。完整仓库也可用 `git show d49e8db:docs/development/progress.md` 离线查阅。

| 主题 | 原始记录 |
| --- | --- |
| 客户端、SDK 和发布 | [语言目录、图标、归档、账号与发布复验](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L9-L61) · [桌面安装包](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L277-L392) |
| 服务端、存储和性能 | [SQLCipher 期限、并发连接与账号注销](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L63-L103) · [局域网延迟、直连和启动监督](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L105-L149) |
| 桌面与进程 | [平台适配、进程退出、文件选择与跨会话等待](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L151-L276) |
| 插件、聊天和首批安装 | [签名、文件传输、媒体、窗口及插件回归](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L393-L704) · [启动和更新](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L896-L910) |
| 容量与恢复 | [执行后端、资源回收、存储故障与测量](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L705-L774) · [当时的验收范围与遗留问题](https://github.com/verloren-droom/Ekdys/blob/d49e8db4406282dd1024cd5e395377c9e3cd3547/docs/development/progress.md?plain=1#L775-L918) |
