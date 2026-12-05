# 统一私密输入与结果日志

直接运行`python3 -m scripts.setup.private`进入中文向导，无需先填写英文参数或向导子命令；显式功能按`inputs`、`mail`、`users`、`client`分组。它统一提供环境条件报告及现有server／CLI私密终端流程。脚本只选择固定环境选项、操作和公开文件位置；管理员根、密码、目录根、SMTP发件地址／授权码、收件邮箱／验证码、客户端凭据及TLS私密材料全部由原Rust终端owner关闭回显后读取。受信控制方、原加密owner、精确候选确认、取消／撤销、一次交付及原期限保持，不建立第二份凭据库。

## 第一次使用只执行这一条

在仓库根目录的本机系统终端执行：

```sh
python3 -m scripts.setup.private
```

不在仓库根目录时，也可使用该脚本的实际绝对路径。脚本按固定顺序逐步询问，直接从四个中文环境问题开始，无需选择功能菜单。没有或不确定的独立状态环境选“没有／不确定”；尚未用Ekdys配置邮件选“尚未配置”；Apple芯片Mac选“macOS，Apple芯片”；没有第二台测试设备选“没有”。每项都可选0取消，错误选择至多重输三次，不替操作者默认提交。

环境问题回答完即保存摘要，并显示**结果日志的完整路径**，例如工作区`.cache/private-setup/run-随机字符.json`。随后才询问是否现在继续真实邮件步骤；资料未备齐可选择“暂不进行”，此前摘要仍保留。使用该路径查阅日志。共享诊断时只提供去隐私的日志文件。日志自动取新文件名，重复运行无需手动更换文件名。环境步骤不需要管理员、邮件配置、CA文件或产品程序，不会发邮件、创建账号或进行平台验收。

## 固定引导顺序与所需材料

每次仍运行同一条命令。引导按以下顺序推进，真实邮件步骤必须明确选择“现在继续”才开始收集公开参数：

| 顺序 | 自动判断的流程 | 要提前准备 |
| --- | --- | --- |
| 1 环境信息 | 依次问独立状态环境、邮件配置状态、设备类型、第二端点；完成即写声明摘要 | 不需要文件或凭据，只选固定数字 |
| 2 邮件准备 | 声明尚未配置时，引导首次配置；声明已有配置时，引导已有配置收件测试。明确选择继续后才问材料 | 首次配置需尚不存在的新部署目录路径及独立可信的**公共SMTP CA证书PEM文件**；已有配置需管理员／邮件密文路径、独立保存的部署标识及两个当前摘要、同一公共CA文件 |
| 3 私密操作与结果 | 关闭公开引导的终端句柄，再启动原Rust私密终端；结束后保存独立操作摘要 | 根、密码、SMTP授权码、邮箱及验证码在原无回显提示中输入；按原确认流程保存材料，不在Python引导中填写 |

第2步用中文逐项问公开路径和独立收据，不要求填写一整行命令。路径支持`~/`及空格，不加引号；不能把TLS私钥当作公共CA，不能临时从密文计算摘要代替独立收据。新部署目录须尚不存在且父目录已存在，防止覆盖已有部署。未准备好时选0取消，已经保存的环境摘要保留；不要把已有部署声明为“未配置”来绕过收据要求。

每个实际步骤有各自摘要；邮件步骤取消、失败或结果未知不覆盖先前环境报告。默认自动创建两个不同日志并显示路径；显式传`--log example.json`时环境报告使用该路径，邮件操作使用同目录的`example-mail.json`，两者均拒绝覆盖旧文件。第2步公开输入共用从引导开始的900秒绝对期限，不因保存环境摘要刷新；原Rust私密操作仍执行自己的原期限。操作失败立即停止，不自动继续或重试。

原Rust终端的确认词保持精确匹配，向导会先给出中文含义：`PRIVATE`确认本人私密终端，`CREATE`确认新建，`SAVED`表示已自行独立保存刚显示的材料，`TEST`选择单封测试，`SEND ONCE`确认发送一次。只在对应提示出现后输入；根／恢复seed／密码及收据由本人独立保管，日志不会替你保存。未选择TEST的配置成功不代表收件通过；显式测试须输入收到的验证码。

在本人未共享、未录制的前台系统终端运行。邮件／账号真实操作须先构建可信程序；默认定位工作区`target/debug/ekdys-server`与`target/debug/ekdys-cli`，安装环境通过`--server`／`--cli`显式选择受信程序，不能指向待验下载候选。工具不自动构建、安装或签发，不使用shell执行参数，不接受秘密参数／环境配置／stdin文件，不录制或转发私密终端。先完成帮助与参数检查；实际执行前禁用并回读core dump上限。中文向导只读取`/dev/tty`的公开选择，保持原终端模式，不读取私密字段；没有前台控制终端时在创建日志／启动操作前拒绝，EOF、取消、非法输入及固定900秒选择期限明确报错。它不延长后续原Rust流程的期限。

## 环境条件报告

首次推荐上方中文向导；熟悉固定参数后也可在仓库根目录运行下列非交互形式，按实际情况选择值，示例不表示已验环境。省略`--log`时会创建唯一的`.cache/private-setup/run-*.json`并显示完整路径；指定日志路径时父目录须已存在，同名文件拒绝覆盖：

```sh
python3 -m scripts.setup.private inputs --authority none --mail not-configured --target linux-arm64 --second-endpoint no
```

| 参数 | 可选值与含义 |
| --- | --- |
| `--authority` | `none`暂无；`separate-system`独立机器／系统账号；`state-service`已有受保护状态服务；`hardware`已有硬件状态能力。已有环境仍须另验其与应用快照的独立关系及接口 |
| `--mail` | `not-configured`尚未配置；`configured`已配置。此处不验证投递／收件 |
| `--target` | `none`、`linux-arm64`、`linux-x64`、`macos-arm64`、`windows`、`android`或`ios`，选择本次可用测试目标 |
| `--second-endpoint` | `no`／`yes`，是否另有操作者可控测试端点；不记录该端点的地址或身份 |

该操作不启动server／CLI、不读取凭据或媒体、不联网。报告固定为以下格式，不含任意文本、私密输入、文件路径、邮箱、IP或设备身份：

```json
{"version":1,"operation":"inputs.report","status":"declared","availability":{"authority":"none","mail":"not-configured","target":"linux-arm64","second_endpoint":"no"}}
```

`declared`只记录操作者声明，不能记作功能或平台验收通过；中断时可能只留下`not_started`，按未完成报告处理。共享诊断时只提供选定的去隐私报告。后续真实操作仍使用下方各自入口，不能把输入报告当作事务收据或授权。

## 操作

新日志文件的父目录须已经存在；同名文件或符号链接明确拒绝，不覆盖旧日志。以下命令中的目录与CA为公开选择，其他秘密按当前提示逐项输入：

```sh
python3 -m scripts.setup.private --log /absolute/path/setup-summary.json mail setup /absolute/path/new-deployment /absolute/path/trusted-smtp-roots.pem
```

首次运行创建受保护管理员和加密SMTP配置，可明确选择单次测试；不选`TEST`则不发送。真实发送还需在原终端核对收件目标并输入`SEND ONCE`，不是运行脚本后自动发信。完整收件、unknown及初始化恢复规则见[邮件操作](local-mail.md)。

已有部署使用以下公开选择，根和密码仍在私密终端输入：

```text
python3 -m scripts.setup.private --log NEW_LOG mail configure ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE new|MAIL_HASH TRUST_ROOTS_PEM
python3 -m scripts.setup.private --log NEW_LOG mail finish-initialization ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE INITIALIZATION_HASH TRUST_ROOTS_PEM
python3 -m scripts.setup.private --log NEW_LOG mail test ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
python3 -m scripts.setup.private --log NEW_LOG mail limits ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
python3 -m scripts.setup.private --log NEW_LOG users initialize ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE
python3 -m scripts.setup.private --log NEW_LOG users finish-initialization ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
python3 -m scripts.setup.private --log NEW_LOG users register ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
python3 -m scripts.setup.private --log NEW_LOG users recover ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
python3 -m scripts.setup.private --log NEW_LOG users change-email USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
python3 -m scripts.setup.private --log NEW_LOG users inspect ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
python3 -m scripts.setup.private --server MEDIA_SERVER --log NEW_LOG users media-permission ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
python3 -m scripts.setup.private --log NEW_LOG users media-history ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
python3 -m scripts.setup.private --log NEW_LOG users limits ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
python3 -m scripts.setup.private --log NEW_LOG users revoke-devices ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID
python3 -m scripts.setup.private --log NEW_LOG users disable ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID
python3 -m scripts.setup.private --log NEW_LOG client init ABSOLUTE_RECORD
python3 -m scripts.setup.private --log NEW_LOG client change|show|probe|login-password|login-device|register-device|revoke-device|rotate-password ABSOLUTE_RECORD PROFILE CURRENT_SHA256
```

`mail limits`与`users limits`在原私密终端认证后选择SHOW或CHANGE，不另设查询／修改别名；必要参数、默认值及上下限见[账号和邮件额度](local-mail.md#查看与修改账号和邮件额度)。

`users revoke-devices`在原私密终端输入精确代次或ALL，再确认REVOKE和精确候选摘要；保留密码登录及设备代次高水位，不发送邮件。

`new|MAIL_HASH`及操作中的竖线表示任选其一，不是shell管道。各操作的参数顺序也可单独使用`--help`查看。`users change-email`在原无回显终端输入本人的用户ID／原密码及新邮箱，不要求管理员密码；目录根／邮件根仍由原受信本地操作者提供。核对新邮箱、明确`SEND ONCE`、输入该次验证码并准确确认目录候选，成功后独立保存新密码／摘要；稳定ID保留，全部旧设备撤销，unknown不自动重试。完整规则见[本人换邮箱](../contracts/host/accounts.md#私密终端本人换邮箱)。客户端语义与独立签名方选择见[连接与账号操作](local-servers.md)。公开当前摘要来自独立保管的先前事务收据；脚本不从密文或响应学习信任。发布私钥继续留在独立签名方，候选及公开签名交付见[更新说明](updates.md#构建与发布文件)。

## 可供读取的日志

不传`--log`时，创建工作区`.cache/private-setup/run-*.json`，目录0700、文件0600；显式日志也以0600、create-only创建。私密终端操作摘要恰含以下四个字段，不包含时间、argv、路径、邮箱、地址、账号／设备ID、部署／记录摘要、验证码、口令、密钥、终端正文或程序输出；环境报告采用上方单独的声明格式：

```json
{"version":1,"operation":"mail.setup","status":"succeeded","exitCode":0}
```

显式`mail test`只有原邮箱验证码验证成功才退出0；未输入验证码明确返回`account_mail_test_unverified`，摘要为failed，不会再次发信。`mail setup`只代表初始化／配置流程成功，未选择TEST时不代表已验证收件。

`operation`仅取帮助中列出的固定操作。`status`为`not_started`、`running`、`succeeded`、`failed`、`interrupted`或`timed_out`；未启动／执行中时`exitCode`为null，观察到进程退出后为实际整数。拒绝确认、输入取消及一般错误可能统一表现为`failed`，不能据退出码推断内部步骤。原Rust入口的静态错误仍显示在终端／stderr，脚本不将它或终端输出复制进日志。

日志在执行前同步写入`not_started`，启动前同步为`running`，观察直接子进程退出后再同步终态。父级930秒仅监督原900秒终端流程并回收直接child，不刷新生产期限或给文件I/O硬实时保证；信号沿原child转发并观察退出。强制终止、日志写入或关闭失败时，日志可能仍处于执行中或不完整，按未确认处理，不自动重试。

日志是去隐私的操作诊断，不是账号／邮件／更新的事务收据。`failed`／`interrupted`／`timed_out`不证明没有持久变更或没有发信；即使`succeeded`也不包含可用于重开记录的期待摘要。原／候选摘要、根和一次密码仍须在本人私密终端独立保存。共享诊断时使用去隐私的摘要日志，终端录屏、滚动历史和实际凭据由操作者保管。

## 失败时看哪里

脚本在本机终端显示固定错误码及适用的stage／errno，不回显错误参数或原始异常正文；私密操作日志继续保持原四字段，不把错误定位变成秘密输出。取消当前步骤时不启动该产品操作；此前已保存的摘要保留。

| 错误码／阶段 | 意义与下一步 |
| --- | --- |
| `private_setup_arguments_invalid` | 参数不完整或无效。直接无参数运行进入中文向导；误传的参数值不会被复制到诊断 |
| `private_setup_platform_unsupported`／`private_setup_terminal_required` | 平台不支持或不是前台控制终端；在本机受支持Unix系统终端执行 |
| `private_setup_guide_timeout`／`private_setup_guide_eof` | 公开选择阶段900秒到期或输入结束，未启动产品操作 |
| `private_setup_choice_invalid`／`private_setup_public_input_invalid` | 数字选项连续三次无效，或公开输入编码／单行长度超过4096B。未启动操作，不把输入正文写入诊断 |
| `private_setup_public_path_invalid`／`private_setup_public_digest_invalid` | 路径或独立保存的部署标识／摘要检查不通过，未启动操作；不从待验文件生成期待值 |
| `private_setup_failed stage=disable_core_dumps` | 无法禁用并回读转储上限，未读取输入 |
| `private_setup_failed stage=public_guide` | 无法打开／使用本机前台终端，当前步骤未启动产品；此前已保存摘要保留 |
| `private_setup_failed stage=create_summary` | 新日志创建／初次同步失败，产品未启动；检查父目录与权限，已有文件／符号链接不覆盖 |
| `private_setup_failed stage=select_tool` | 可信程序缺失或不可执行，产品未启动；核对路径或本地构建。日志仍为not_started |
| `private_setup_failed stage=run_tool` | 子进程启动、等待或回收失败；先核对记录与日志，不自动重试 |
| `private_setup_failed stage=write_summary`／`private_setup_summary_close_failed` | 结果日志写入／关闭未确认；产品可能已执行，保留记录并对账 |
| `private_setup_interrupted` | 向导或执行被中断；执行阶段沿原直接child回收，日志和产品结果分别判断 |

原Rust终端仍显示各账号／邮件契约的静态错误，通用日志status或退出码不能替代内部事务状态。执行失败、unknown或日志失败均不得据此再次初始化、补发或覆盖记录。


## 运行参数与命令整理

账号与邮件已有加密配置入口：`mail limits`及`users limits`先认证原管理员，再由原Rust终端查看或修改，具体字段、单位、范围、确认和现有命令职责统一见[本机运行参数](local-mail.md#查看与修改账号和邮件额度)。`users change-email`是统一的本人换邮箱入口。默认无参数中文引导仍保持固定顺序；无需重新组合秘密参数，日志继续只保存四字段状态。配置正文、邮箱、候选摘要和秘密不进入结果日志。

共享媒体授权使用上面的`users media-permission`，不拆成多条grant／revoke命令；在原无回显终端固定顺序选择操作和精确对象。需要`media`特性的可信server构建，以及已审查包和存储引用的独立摘要；根、账号ID、记录选择及期限均只在Rust提示后输入。默认首次向导仍负责环境和邮件准备，不自动启动授权。选择材料、确认步骤与错误恢复见[本机操作](local-mail.md#共享媒体政策的授予与撤销)，四字段日志规则保持。

`users media-history`在原无回显终端固定顺序选择ARCHIVE或INSPECT，复用账号目录根，无需提供新的秘密。ARCHIVE会明确撤销本段全部共享媒体政策，先保留加密旧段、再准确确认新目录摘要；详细步骤及unknown对账见[历史归档操作](local-mail.md#共享媒体历史归档与换段)。四字段日志不含归档路径、摘要、账号、正文或根。
