# 关键契约

从下表进入协议定义，查阅输入、限制、授权、提交点及失败后的状态。各契约标注自己的评审范围，交付和平台验证分别记录在[实施进度](../development/progress.md)和[平台矩阵](../clients/platforms.md)。

## 契约清单

| 主题 | 定义与入口 |
| --- | --- |
| 账号与管理员 | [账号、身份和管理操作](host/accounts.md) · [邮件与验证码](host/mail.md) · [账号角色](../product/accounts.md) |
| 连接与事件 | [服务器配置与插件绑定](host/server-connections.md) · [会话与认证传输](host/event-sessions.md) · [事件、请求与取消](host/events.md) · [可选直连](host/peer-connections.md) |
| 插件安装与更新 | [来源、归档与包更新](host/package-sources.md) · [包内容校验与部署选择](host/package-admission.md) · [原生程序更新](host/self-update.md) |
| 插件执行 | [宿主、能力与依赖](host/plugin-host.md) · [权限与同意](../security/permissions.md) · [worker 协议](host/worker.md) · [沙盒边界](../security/sandbox.md) |
| 客户端呈现 | [声明式控件](host/widgets.md) · [客户端桥接与交互](host/client-ui.md) · [文字剪贴板](host/clipboard.md) · [可选媒体组件](host/media.md) |
| 存储与恢复 | [受控记录与事务](host/storage.md) · [内存记录保护](host/data-protection.md) · [SQLCipher 参考适配](host/encrypted-storage.md) |
| 供钥与状态验证 | [系统供钥](host/key-source.md) · [供钥记录](host/provider-record.md) · [当前状态核验](host/current-state.md) |

本地安装、运行授权和服务端部署各有独立的检查。图形安装可选填预期 SHA-256。运行前按已选包摘要复核内容，服务端部署还须验证受信配置及管理员权限。 [图形安装](host/package-sources.md#图形客户端安装) · [安装与执行](host/package-admission.md#安装执行与所有权)

## 宿主与应用契约分层

通用身份、能力、存储、传输和控件协议位于本目录的 `host/`。插件拥有自己的数据模型、操作与确认语义，随插件维护文档和行为样例。跨插件调用通过宿主检查调用方、提供方和权限。 [插件目录](../../plugins/README.md) · [插件系统](../plugins/system.md) · [SDK 指南](../../sdk/ts/GUIDE.md)

通信认证、持久数据保护、数据外发及部署处置要求由安全规范维护。实现应能区分请求已接收、操作已提交和提交结果未知，并为队列、重试、缓存及资源回收定义边界。 [通信加密](../security/cryptography.md) · [数据保护](../security/data-protection.md) · [E2EE 与外发](../security/data-sharing.md) · [纵深防御](../security/defense.md)

## 每份具体契约必须回答

- 谁创建、持有、授权和回收资源，调用方可观察哪些结果。
- 输入如何编码和校验，超限、过期、取消、重复提交及恢复如何处理。
- 哪个操作构成提交，回执丢失后如何核对；新旧调用方与提供方如何协商或拒绝。
- 哪些行为已经评审，证据覆盖哪些实现和平台。状态使用 Draft、Reviewed、Released、Deprecated 或 Retired，变更状态时记录依据。

## 兼容与公共定义

宿主协议、插件领域协议、内部 IPC、SDK 和持久格式分别维护版本。契约列出调用方与提供方的支持组合、整数范围、时间单位、字段变化和拒绝行为。跨端实现沿用相同的行为样例。 [兼容性分层](../development/engineering.md#兼容性分层) · [插件开发与发布](../plugins/system.md#ts-优先js-兼容的开发体验)

## 修改规则

接口或持久格式变化时，同批更新所属契约、实现和验收样例。在模板中记录维护者、评审范围、兼容性及验证结果。 [契约模板](../templates/contract.md) · [开发流程](../development/workflow.md) · [需求映射](../product/requirements.md)
