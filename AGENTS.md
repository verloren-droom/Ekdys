# Ekdys 工程协作约定

适用于整个仓库。按当前需求和实际依赖迭代，先明确范围与验收条件，再推进已授权的工作。以用户最新明确指令为准。

## 工作入口

| 事项 | 依据 |
| --- | --- |
| 项目、需求与进度 | [README](README.md) · [文档导航](docs/README.md) · [需求](docs/product/requirements.md) · [路线图](docs/development/roadmap.md) · [进度](docs/development/progress.md) |
| 模块职责、接口和失败语义 | [架构](docs/architecture/overview.md) · [契约索引](docs/contracts/README.md) |
| 开发、验证和发行 | [开发流程](docs/development/workflow.md) · [工程规范](docs/development/engineering.md) · [验证规范](docs/development/verification.md) · [平台矩阵](docs/clients/platforms.md) · [构建与发行](docs/development/updates.md) |

## 模块与平台

- Flutter GUI 负责呈现、图形输入和临时视图状态，经受控桥接调用 CLI。CLI 负责非图形客户端逻辑，服务端维护账号与部署状态，领域逻辑随插件维护。 [架构](docs/architecture/overview.md#模块职责) · [客户端桥接](docs/contracts/host/client-ui.md)
- 桌面交互以 macOS 为参考，各端优先共用页面、组件和逻辑。布局按窗口与输入方式适配，系统 API、系统权限及必要差异留在适配层。正式客户端不使用 WebView。 [客户端呈现决策](docs/decisions/0011-native-client-ui.md)
- 共享核心保持平台无关。公共定义与可变状态各有唯一维护者，资源明确创建、取消、关闭和回收责任。源码、资源与夹具按职责归位。 [工程规范](docs/development/engineering.md#底层核心与边界) · [仓库结构](docs/README.md#仓库结构)

## 安全边界

- 授权由受信宿主执行，在操作开始及敏感提交或交付时复核身份、范围、权限和代次。无有效同意时拒绝，扩权重新确认，失效授权不得恢复。 [权限规范](docs/security/permissions.md)
- 应用网络通信强制认证加密并校验对端，开发和测试同样执行。机密数据及其派生副本走受控加密路径。密钥不可用或数据损坏时锁定或拒绝访问，保留原密文。 [加密基线](docs/security/cryptography.md) · [数据保护](docs/security/data-protection.md)
- 秘密通过契约指定的通道输入，禁止写入命令参数、环境变量、日志、仓库或产物。外发须明确数据范围和接收方，诊断包外发前人工核对授权和脱敏结果。 [数据保护](docs/security/data-protection.md) · [数据外发](docs/security/data-sharing.md)
- 从独立可信来源取得信任根和期望摘要，按契约核验插件和更新包。受保护内容先认证，再解析或有界解压。按目标平台落实隔离、资源上限和秘密进程的启动保护，缺少必需保护时拒绝执行。 [插件包准入](docs/contracts/host/package-admission.md) · [原生更新](docs/contracts/host/self-update.md) · [沙盒规范](docs/security/sandbox.md)
- 区分失败、已提交和结果未知。未知提交按契约对账，禁止自动重放或覆盖。拒绝过期结果，显式关闭并确认资源回收。 [事件与取消](docs/contracts/host/events.md) · [存储契约](docs/contracts/host/storage.md)

## 代码与审查

- **严禁过度防御与伪严谨。** 同一信任边界内沿用已有保证。新增校验、兜底、重试或状态须有实际场景或契约依据。明确状态的设置与清除时机，保留各边界要求的校验。
- **严防文件膨胀，写短直代码。** 优先复用现有实现，按职责组织新增逻辑。避免空壳抽象、需求外开关和并行实现。命名直接表达用途，注释说明设计原因和关键约束。
- 边界变化先更新契约，沿调用链核对兼容性和稳定错误码。替换未发布接口时同步调用方、SDK、示例、测试和文档，移除旧实现。已发布接口按支持范围处理迁移。 [开发流程](docs/development/workflow.md#契约先行的范围) · [兼容性分层](docs/development/engineering.md#兼容性分层)
- 部署路径由显式参数、受信配置或实际运行位置确定。产品版本和构建号从对应构建配置读取。构建使用仓库固定的工具链，依赖评估按技术政策执行。 [工程规范](docs/development/engineering.md) · [技术政策](docs/development/technology-policy.md)
- 审查以实际调用和输出为依据，检查回归、竞态、资源泄漏和性能退化。修复后按原条件复验。

## 验证与交付

- **服务端部署验收走局域网。** 测试客户端连接受信启动配置选定的单个私网 IPv4 地址并校验对应 TLS 证书。使用合成数据，仅放行指定测试来源。无可用私网地址时验收失败，禁止回退到回环。专项夹具按验证规范执行。 [启动配置](docs/development/local-servers.md#标准服务端启动配置) · [验证规范](docs/development/verification.md#按风险选择验证)
- 实现时做定向检查，交付时运行适用的完整计划。沿真实入口验证正常、拒绝、故障与恢复。文档检查用 `python3 -m scripts.checks.docs`，工作区全检用无参数的 `python3 -m scripts.checks.workspace`。 [验证节奏](docs/development/verification.md#验证节奏)
- 按低配设备约束资源，性能优化按同条件比较，保留必要的安全开销和完整验收条件。具体预算及存储验收步骤以验证规范为准。 [性能基线](docs/development/verification.md#性能基线)
- 按实际环境记录构建、签名、原生运行、安装和更新结果。注明覆盖范围与未验事项，保留历史失败证据。 [平台矩阵](docs/clients/platforms.md#测试层次与证据) · [进度](docs/development/progress.md)

## Git 与发布

- 保留他人改动，按任务约定使用分支，只暂存本次提交的路径，提交前核对暂存区。提交使用 Conventional Commits。提交、推送、打标签、改写历史、发布和部署按任务授权执行。 [贡献指南](CONTRIBUTING.md)
- 服务端单独发行，客户端和插件按各自渠道交付。macOS 客户端使用 DMG，Windows 客户端使用安装 EXE。签名私钥留在专用签名环境。发布前按发行规范核对源码、产物和适用的签名、安装与更新证据。 [构建与发行](docs/development/updates.md)
