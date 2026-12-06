# 贡献指南

开发采用「关键契约先行＋短周期迭代＋针对性测试」。完整规则见 [开发流程](docs/development/workflow.md)。

文档入口与更新规则见 [文档总入口](docs/README.md)。

## 一次变更的最短路径

1. 查看 [需求与就绪状态](docs/product/requirements.md)、[已确认决策](docs/decisions/README.md)，理解 [架构边界](docs/architecture/overview.md)。
2. 在任务或 PR 中填写 [变更说明](docs/templates/change.md)：问题、验收条件、范围、风险、验证方式。不要为简单文案改动创建一套设计文档。
3. 行为契约改变时先更新 [关键契约](docs/contracts/README.md) 或新建具体契约；跨边界、难以回退的技术选择记录 [ADR](docs/templates/adr.md)。
4. 用短分支完成一个可验收结果。分支可用 `docs/主题`、`feat/主题`、`fix/主题`。提交信息遵循 Conventional Commits 1.0，首行写成 `type(scope): description` 或 `type: description`，例如 `fix(worker): handle truncated requests`。需要补充原因或影响时，空一行后写正文。
5. 执行与风险匹配的检查，结果写进 PR。文档使用 `python3 -m scripts.checks.docs`；M1 Rust、TS/JS 与 CLI 的验证入口和限制见 [本地宿主验证记录](docs/development/m1/local-host.md)，SDK 的构建和测试命令见 [SDK 开发指南](sdk/ts/GUIDE.md#在仓库中构建与测试)。
6. 对照 [PR 模板](.github/pull_request_template.md) 审查。处理完适用问题再合并，未验证平台必须明确标注。

## 工程约定

按模块的所有权划分改动。共享接口变更要同步调用方、SDK、样例与契约。仓库布局、命名、依赖和生成物规则见[工程规范](docs/development/engineering.md)及[协作约定](AGENTS.md)。涉及新依赖时核对[技术维护规范](docs/development/technology-policy.md)，涉及插件能力时先核对[扩展点](docs/plugins/system.md)。

公开问题、日志和 PR 只使用合成数据。持久格式或部署变更须说明兼容范围、迁移和失败恢复，并提供适用验证。[开发流程](docs/development/workflow.md#发布与回退)

当前验收范围和未关闭的问题由[实施进度](docs/development/progress.md)维护，交付顺序见[路线图](docs/development/roadmap.md)。
