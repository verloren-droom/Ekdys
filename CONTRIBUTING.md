# 贡献指南

本指南适用于缺陷修复、功能开发和文档贡献。 [文档导航](docs/README.md) · [开发流程](docs/development/workflow.md)

## 报告问题

提交 Issue 时写明版本、平台、复现步骤、预期与实际结果。功能建议请说明使用场景和期望行为。公开 Issue、PR 或日志只使用合成数据，勿附真实凭据或用户数据。

## 准备改动

- 每个 PR 聚焦一项可验收的改动。已有相关 Issue 时在 PR 中关联，分支按任务约定使用。 [仓库协作约定](AGENTS.md)
- 修改公共接口、协议、权限或持久格式时先更新相关契约，并同步受影响的调用方、SDK、示例和测试。难以回退的技术取舍记录 ADR。涉及部署或数据迁移时说明兼容范围、迁移与失败恢复。 [契约先行](docs/development/workflow.md#契约先行的范围) · [ADR 模板](docs/templates/adr.md) · [发布与回退](docs/development/workflow.md#发布与回退)

## 验证

在仓库根目录运行与改动匹配的检查。纯文档改动运行文档检查，行为变更先做定向回归，交付时运行适用的完整计划。 [验证节奏](docs/development/verification.md#验证节奏)

| 改动范围 | 检查入口 |
| --- | --- |
| 文档 | `python3 -m scripts.checks.docs` |
| 工作区全检 | `python3 -m scripts.checks.workspace` |
| Flutter 客户端 | [构建与检查](apps/ekdys-client/README.md#构建与检查) |
| 插件 SDK | [SDK 构建与测试](sdk/ts/GUIDE.md#在仓库中构建与测试) |

其他专项验证见 [仓库工具](scripts/README.md#检查)。

## 提交与 PR

- 只暂存本次提交涉及的文件。提交遵循 Conventional Commits 1.0，首行用 `type(scope): description` 或 `type: description`，如 `fix(worker): handle truncated requests`。需要说明原因或影响时，空一行后写正文。
- 按 PR 模板说明变更目的、影响范围、验证命令和实际结果，标明未验证的平台或场景。按审查意见补充修改和验证。 [PR 模板](.github/pull_request_template.md)
