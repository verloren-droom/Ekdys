# 文档导航

[客户端](../apps/ekdys-client/README.md) · [自建服务器](../apps/ekdys-server/README.md) · [插件目录](../plugins/README.md) · [进度](development/progress.md) · [路线图](development/roadmap.md)

## 搭建与运行

| 任务 | 指南 |
| --- | --- |
| 编辑与分享主题 | [主题示例](../apps/ekdys-client/themes/README.md) · [文件格式](../apps/ekdys-client/themes/FORMAT.md) |
| 部署并管理服务端 | [快速部署](../apps/ekdys-server/README.md#快速部署) · [服务器配置](development/local-servers.md) |
| 构建客户端与原生程序 | [客户端构建](../apps/ekdys-client/README.md#构建与检查) · [构建与发行](development/updates.md) · [媒体组件](development/media.md) |
| 配置账号与邮件 | [发信邮箱](development/local-mail.md) · [私密输入向导](development/private-setup.md) · [外部材料](development/external-inputs.md) |
| 开发和测试插件 | [TypeScript SDK](../sdk/ts/README.md) · [SDK 开发指南](../sdk/ts/GUIDE.md) |
| 运行检查 | [仓库命令](../scripts/README.md) · [测试资料](../tests/README.md) · [验证规范](development/verification.md) |

## 按开发任务查阅

| 主题 | 入口 |
| --- | --- |
| 产品与架构 | [产品需求](product/requirements.md) · [统一账号](product/accounts.md) · [模块职责](architecture/overview.md) · [核心能力](architecture/core-design.md) · [可行性评估](architecture/feasibility.md) |
| 宿主与协议 | [契约索引](contracts/README.md) · [插件系统](plugins/system.md) · [宿主](contracts/host/plugin-host.md) · [账号](contracts/host/accounts.md) · [邮件](contracts/host/mail.md) · [可选直连](contracts/host/peer-connections.md) |
| 安装客户端 | [平台支持](clients/platforms.md) · [界面桥接](contracts/host/client-ui.md) · [原生呈现决策](decisions/0011-native-client-ui.md) · [框架评估](clients/evaluations/README.md) · [iOS 分发](clients/ios-distribution.md) |
| 安全 | [信任边界](security/overview.md) · [权限](security/permissions.md) · [通信加密](security/cryptography.md) · [数据保护](security/data-protection.md) · [沙盒](security/sandbox.md) · [纵深防御](security/defense.md) · [E2EE 与外发](security/data-sharing.md) |
| 工程与决策 | [贡献指南](../CONTRIBUTING.md) · [开发流程](development/workflow.md) · [工程规范](development/engineering.md) · [技术政策](development/technology-policy.md) · [ADR](decisions/README.md) |
| 验证记录 | [M1 宿主](development/m1/README.md) · [M2 存储与恢复](development/m2/README.md) · [历史实测](development/history/README.md) |

## 仓库结构

| 目录 | 内容 |
| --- | --- |
| `apps/` | 客户端、服务端、CLI 与 worker，以及各自的原生资源 |
| `crates/` | 宿主、协议、执行、存储、更新等共享 Rust 模块 |
| `plugins/` 与 `sdk/` | 第一方插件、各自的业务文档和公开插件 SDK |
| `scripts/` 与 `tests/` | 构建、发布、验收命令和跨模块测试夹具 |
| `assets/logos/` | 应用标志源文件索引与资源生成方式 |

## 更新规则

需求、接口和技术决策分别维护在 `product/`、`contracts/` 和 `decisions/`。插件文档随源码维护。历史报告保留验证条件和失败记录。

修改文件或标题后，在仓库根目录运行 `python3 -m scripts.checks.docs` 检查本地链接和锚点。
