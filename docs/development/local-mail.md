# 本机管理员与邮件验证

本流程用于没有真实管理员环境的本机操作者：创建受保护管理员记录、以该管理员配置SMTP，再显式选择发送一封验证码邮件并验证收件。生产入口位于server的`app/accounts/terminal`，复用[账号](../contracts/host/accounts.md)和[邮件](../contracts/host/mail.md)owner。它不开监听端口，不交付公开注册、普通用户日常登录或远端管理员会话。

可用[统一脚本](private-setup.md)执行这些流程并保存去隐私的结果日志；脚本不收集或记录秘密，原私密终端负责手动输入。

## 操作前准备

使用本人未录制、未共享的系统终端；不要在代理工具、聊天、CI或会记录输出的终端中输入真实秘密。所有输入关闭回显，粘贴后按Enter；每次只回答当前提示，预先排队的后续输入会被丢弃。准备独立密码管理器保存部署标识、账号根、邮件根、恢复签名seed、随机管理员密码与两个记录的期待摘要。终端会显示初始化材料；这些内容仍可能留在本人的终端滚动历史中，完成独立保存后按自己的终端设置清理。

选择发件人的邮箱及服务商公布的证书名称、端口，并独立核对公网 IPv4。常规授权码服务选择隐式 TLS 1.3 和 AUTH LOGIN。Outlook.com 选择 `OAUTH2`，官方端点为 `smtp-mail.outlook.com:587`，使用 STARTTLS 和委托 OAuth2。邮箱网页登录密码不用于 OAuth2。收件邮箱可用其他服务商。 [Microsoft Outlook.com 邮件设置](https://support.microsoft.com/en-us/office/pop-imap-and-smtp-settings-for-outlook-com-d088b986-291d-42b8-9564-9c414e2aa040)

Outlook 发件人需通过能登录个人 Microsoft 账号的受信应用取得 `https://outlook.office.com/SMTP.Send` 委托访问令牌。在微软授权页面用发件账号登录，取得短期访问令牌后只填入本机无回显终端。Ekdys 使用该令牌发信并保存在既有密文配置中。令牌签发与刷新由授权客户端负责，到期后由管理员通过 `mail configure` 换入新令牌。 [Microsoft SMTP OAuth2](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth)

独立可信PEM根文件最多64KiB；只放操作系统／管理员已信任的CA，不从SMTP对端或来历不明的网页安装信任根。根证书是公共信任材料，不是明文秘密配置。所选IP改变时，管理员核对后显式更新配置；程序不自动切换DNS结果。

## 创建并验证

按[固定工具链](m1/rust-toolchain.md)构建server；本机开发产物为`target/debug/ekdys-server`。已完成本批检查的工作区不需要再次构建。命令中的新目录必须是绝对路径、父目录已存在且本人控制；若目录已存在则明确拒绝，不覆盖旧部署。

只初始化管理员时执行 `ekdys-server --admin-terminal setup ABSOLUTE_NEW_DIRECTORY`。它在新目录的 `administrator/record.enc` 创建第一个管理员，生成随机初始密码，并要求操作者用交付的账号材料重新认证一次。SMTP 可独立配置。正常启动打开已初始化记录。管理员身份由服务端原账号记录和认证回执确定。

```sh
./target/debug/ekdys-server --mail-terminal setup "$HOME/.ekdys-mail-local" /absolute/path/to/trusted-smtp-roots.pem
```

1. 输入`PRIVATE`和`CREATE`确认私密终端及新目录。程序只创建0700目录，账号与邮件记录使用分离子目录。
2. 将部署标识、独立账号根／邮件根和恢复签名seed存入密码管理器，输入`SAVED`。恢复seed由受信初始化前端用于原enrollment签名，随后销毁，不写恢复文件。
3. 账号owner创建固定名称`admin`及随机密码；保存终端JSON中的`password`和`recordHash`，输入`SAVED`。随后重新输入账号根与密码完成真实管理员认证。
4. 按提示选择 `LOGIN` 或 `OAUTH2`，填写 SMTP 名称、公网 IPv4、端口和发件邮箱。授权码可留空，启动注册服务后在客户端首次填写。程序准备密文候选，显示`Mail candidate hash`和首次配置的`Initialization selection`；两个摘要都独立保存，准确回输活动候选摘要才发布。记录采用0600密文文件，不生成JSON配置或明文临时件。
5. 输入`TEST`进入单封测试，或直接Enter完成配置。测试要求从独立保管重新输入邮件根、本人控制的收件箱，再输入`SEND ONCE`确认。每次命令最多调用一次发送，不自动重试。
6. `Provider accepted`只说明服务商接受，尚不证明进入收件箱。收到邮件后在当前终端输入八位验证码；原300秒内验证成功显示`Inbox code verified once`。此证明立即丢弃，不创建账号或登录会话。直接Enter表示收件验证未完成，返回`account_mail_test_unverified`及非零退出；只有验证码实际验证成功才能使显式`mail test`的去隐私日志为succeeded。已经提交的邮件不重发，初始化／配置也不会回滚。

整个终端交互固定900秒；发送沿原期限且最多15秒，收件码按选定配置的有效期，默认300秒。Ctrl-C／Ctrl-D／Ctrl-Z、超限、EOF或错误确认均拒绝，不将空输入视为授权。正常和错误返回均显式恢复终端；强制终止无法保证恢复，必要时在本人终端运行`stty sane`。

## 恢复中断与后续配置

已发布的密文及候选状态保留，不自动删除或重新初始化。账号已创建而邮件尚未配置时，使用独立保存的部署标识、管理员期待摘要、账号根／密码和邮件根恢复配置：

```text
ekdys-server --mail-terminal configure ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE new TRUST_ROOTS_PEM
```

更新已有邮件记录时将`new`替换为独立保存的当前`MAIL_HASH`，新摘要也须保存和准确确认。完整记录路径分别是新目录下的`administrator/record.enc`及`mail/record.enc`。不要读取密文文件再自行计算摘要作为“当前信任”；摘要应来自先前独立保存的事务收据。

初次配置输入管理员的登录邮箱，发信邮箱留空时使用该地址。SMTP 服务商必须为所选发信地址提供授权。已启用邮件服务时，管理员可以在客户端「服务器管理 → 用户管理 → 注册审批 → 发信邮箱」修改地址，输入服务商提供的 SMTP 授权码或 OAuth 访问令牌。后续注册和找回密码发信会使用新设置。部署方一次配置受信 SMTP 端点和证书。首次在客户端填写授权材料时，服务器会验证 TLS、认证及发件地址。验证通过才保存；验证失败时保留原设置。部署方也可以使用下列私密终端命令更换发信账号。

```sh
ekdys-server --mail-terminal sender ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
```

终端验证管理员身份和独立邮件根后，显示当前发信地址。输入新地址及对应授权材料，核对候选摘要并确认。命令保留 SMTP 服务器、TLS 设置和既有验证码额度。使用确认后的新摘要重载注册服务；切换服务商时使用完整的 `configure`。

初次配置已发布但预算或最终激活中断时，保存全部密文，以事先独立保存的`Initialization selection`执行：

```text
ekdys-server --mail-terminal finish-initialization ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE INITIALIZATION_HASH TRUST_ROOTS_PEM
```

输入原邮件根并明确`FINISH`；只接受不可发信的初始化记录和未使用空预算，完成后独立保存新活动摘要。活动记录即使预算缺失也不能通过此入口重置，损坏或丢失时恢复对应可信备份再显式重开。匿名配置通道的准备收据已统一为`mail_configuration_prepared HASH REVISION INITIALIZATION_HASH|-`，无旧格式兼容。初始化和预算不构成跨文件原子事务，unknown保留候选，不自动补发或回滚。

每份选定配置的`原文件名.sends.enc`与SMTP配置同为0600密文，注册、恢复、换邮箱、测试共用：默认滚动60秒8次、同规范邮箱300秒一次、至多64项，发送前持久预留，失败或unknown不退款；重启及修改SMTP设置不刷新。缺失／损坏／倒退时钟均在网络提交前拒绝。有效挑战的验证次数也持久保留（默认64次／60秒、单邮箱5次／300秒）；验证码仍进程内，公开客户端／来源多维预算及全局权威另验；实际60秒窗口补验由`python3 -m scripts.checks.account_budget`同时覆盖普通认证和邮件，原生存储计划之后可追加`--sqlcipher-prefix`；不会调用真实SMTP。完整边界见[发送预算](../contracts/host/mail.md#选定smtp配置的持久发送预算)。

仅测试已配置的发送器：

```text
ekdys-server --mail-terminal test ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
```

每次重新认证真实管理员，不接受普通角色、可下发权限、插件代理或管理员字符串。`Delivery UNKNOWN`表示可能已经发送；检查原收件箱和原验证码，不能把它当未发送再次执行。若初始化后丢失密码，应使用原账号签名恢复流程处理；不要覆盖原目录或生成新的账号根接管。

## 普通账号目录与登记

以下入口由同一管理员会话管理普通目录，不要求手工编写socketpair启动器。先建立独立0700用户目录，准备独立保存的用户目录根（32B、64字符hex），不能复用管理员／邮件根。命令中的摘要均来自先前独立保存的收据，不能临时从密文计算后视为当前信任。

```text
ekdys-server --users-terminal initialize ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE
ekdys-server --users-terminal finish-initialization ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
ekdys-server --users-terminal register ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
ekdys-server --users-terminal inspect ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
ekdys-server --users-terminal disable ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID
```

每次在本人私密终端输入`PRIVATE`、管理员根／密码及用户目录根；输入均不回显。初始化只创建新目录记录，显示候选摘要／修订；独立保存并准确回输摘要才提交。已有记录拒绝覆盖；中断后按原／候选选择对账。账号目录采用内部v6；旧格式明确拒绝，不自动迁移。初始化同时create-only保存邻接`原文件名.attempts.enc`加密预算。若账号记录已落盘而预算未完成，只能以独立保存的候选摘要执行上述`finish-initialization`，输入FINISH确认；仅空目录修订0可补齐缺失预算或同步确认未使用的空预算，已有账号或已使用预算拒绝重置。普通打开／登录从不创建缺失预算，非空目录只能恢复对应可信备份再显式重开。

登记要求原密文SMTP配置，再输入邮件根及拟登记用户控制的邮箱；核对收件目标并输入`SEND ONCE`后才发送一次。操作者负责获得该收件人的明确同意；不要使用本流程群发。`accepted`仅表示服务商接受；`unknown`保留原验证码，不重发。输入原邮件的八位码后生成固定普通用户身份；保存并确认精确候选摘要，成功后仅在私密终端一次交付随机密码及当前摘要。由操作者沿用户自己的受信秘密通道交付，禁止复制到日志／仓库；没有补发密码的接口。登记不产生管理员或Host grant。

`inspect`在输入全部秘密后，明确输入`INSPECT`才在本人私密终端显示一次v3 JSON，包含所选账号记录摘要／修订、最多64个账号的ID／规范邮箱／启停状态、每账号最多8个设备的公钥／代次，以及当前段最多64条共享媒体授权／撤销历史mediaPermissions及mediaArchiveHash／mediaArchivedMillis归档锚点。政策历史仅含账号、签发管理员、对象摘要、操作和时间等元数据，不含私有凭据实例；授予／撤销通过下述media-permission私密终端或可信Rust装配接口执行。查询不修改账号或普通登录预算，不显示密码、验证码、KDF验证材料或根。结果只反映已独立选定的目录，不是新的current信任来源。确认、查询及交付共用最多15秒且不越过原900秒父期限；取消或拒绝不显示邮箱。自动化受信控制方可使用`--inspect-users ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH`，经原匿名同UID秘密通道输入管理员根32B＋密码64B＋目录根32B并SHUT_WR，完整结果仅回到该通道，stdout只有静态状态。不要重定向为普通目录清单文件，查询后选定目标仍须沿原停用确认流程。完整输出和失败规则见[查询契约](../contracts/host/accounts.md#管理员查询普通账号目录)。

终端原父期限900秒；发送最多15秒，验证码有效期按选定邮件配置，默认300秒，收码后验证／准备／确认／提交最多15秒并受父期限／验证码／会话到期共同约束。候选确认也计入这15秒，应预先准备独立保存。停用需核对精确用户ID，输入`DISABLE`及准确候选摘要；停用不可通过此入口恢复，旧密码／设备在选定目录内拒绝。提交后输出失败为unknown，不自动重试。此受控本地登记尚不等于公网自助注册、多用户远端管理、全局current或真实邮件收件资格。

## 实际证据范围

2026-11-16对`smtp.yeah.net:465`选定IPv4执行的无认证探测通过TLS1.3、完整证书链／名称验证及AUTH LOGIN能力检查，未执行AUTH、MAIL或DATA。该次对应公共根的DER与独立系统CA库精确匹配；临时公共根文件、地址及探测收据见本批[进度](history/accounts-peers.md#本机管理员初始化与邮件验证终端)。IP与服务能力可能变化，具体账号是否可认证、授权码是否有效和收件是否成功，须由操作者在上述真实终端流程完成。其余邮件提供方、其他OS及长期运行资格分别验收。

## 普通用户本地凭据轮换

现有`--login-user FILE DEPLOYMENT EXPECTED_HASH USER_ID`的匿名同UID秘密通道支持操作6：输入当前密码64B，收到无秘密候选摘要／修订和`revokesAllDevices=true`后，独立保存准确摘要，再交付hash32B并关闭输入半端；新随机密码仅在此秘密通道一次返回，stdout不显示密码。提交会同时撤销本人全部旧密码会话、已登记设备及未完成设备挑战，后续须使用新摘要／新密码重新登录并显式登记设备。不能把设备会话当密码会话操作，不能选择或管理其他账号。

此匿名入口共用原15秒及900秒会话上限；普通用户远端人工终端由ekdys-cli提供，见[私密终端账号操作](local-servers.md#私密终端账号操作)，GUI仍待交付。操作者／受信控制方必须在提交前准备好独立保管及安全接收，不能把密码放入命令行、环境或普通文件。`user_password_rotation_unknown`表示提交或交付无法确认；保留原hash、候选hash及密文显式对账，不自动重试、回滚、换密码或重放旧请求。原密码不能取回；可经下节管理员在场的邮箱验证生成新凭据，也不证明历史副本全局撤销；完整边界见[账号契约](../contracts/host/accounts.md#本人密码轮换与全部旧设备撤销)。

普通密码登录、设备登录挑战及敏感密码轮换／换邮箱重新认证共用目录可配置的加密持久预算（默认8次／60秒），成功与失败均消耗，退出／进程重启不退款；超限明确返回错误，不自动重试或等待。该预算不包括公开客户端／来源等多维跨重启配额；SMTP发送已由独立邮件预算覆盖，也不证明全局current或防整体回滚。

## 普通账号丢失密码后的邮箱恢复

```text
python3 -m scripts.setup.private --log NEW_LOG users recover ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
```

也可用`ekdys-server --users-terminal recover`后接相同公开选择。管理员根、密码、普通目录根及邮件根仍只在原无回显终端输入。随后输入独立确认的普通账号ID；终端仅显示该账号及其原验证邮箱，输入`RECOVER`确认目标，再输入`SEND ONCE`允许一封恢复邮件。不能另填恢复邮箱、恢复停用账号或用普通注册码代替恢复码。仅适用于管理员在本机协助，公开自助找回仍待交付。

输入原邮箱 16 位恢复码后，独立保存并准确确认候选摘要；成功会撤销旧密码和全部在册设备，设备代次不复用，新密码只向该私密终端交付一次，须通过用户的受信秘密通道交给本人。原密码不可取回，新的凭据也不写普通文件或摘要日志。发送与收码后提交各最多15秒，父期限900秒，验证码按选定邮件配置到期（默认300秒）且不刷新；应事先准备独立保管。

拒绝／取消不发布新凭据，已消费的码不复活。发信UNKNOWN不能自动重发，提交／交付unknown保留原／候选摘要及密文显式对账，不自动重做恢复；日志仍只有operation、status、exitCode与version，不能证明没有发信或没有持久变更。实际服务商投递尚需本人明确测试，完整语义见[恢复契约](../contracts/host/accounts.md#管理员在场的普通账号邮箱恢复)。

## 本人私密换邮箱

```text
python3 -m scripts.setup.private --log NEW_LOG users change-email USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
ekdys-server --users-terminal change-email USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
```

本人账号ID、原密码、新邮箱、目录根及邮件根全部在原无回显Console输入；不要求管理员密码。此入口由受信本地部署操作者提供原目录和邮件选择，不向远端用户交付根，也不等同公开远端自助换邮箱。原密码登录及重新认证共用原持久预算，设备会话不能代用。新邮箱拒绝原地址或目录内任何已有地址（包括停用用户），只规范化DNS域。

核对终端显示的新邮箱及“撤销旧密码与全部设备”，明确`SEND ONCE`后才寄一次独立用途验证码；unknown使用原挑战，不能重发。重新认证起最长300秒并受原会话／900秒终端期限约束；发信及验证后的候选准备／确认／提交各最多15秒。准确保存和确认候选后一次事务更新邮箱／密码与设备撤销；稳定ID／普通角色／设备代数保留，旧邮箱不能继续用于此账号恢复。新密码和当前摘要只向私密终端一次交付，独立保存，不进脚本日志。提交未知保留候选、停止操作，按原收据显式核对，不覆盖或自动重试。

实际本机证据分别覆盖原目录换邮箱旅程、合成TLS1.3的换邮箱模板及人工终端认证／目标／拒绝／取消与去隐私日志；真实邮件收件及完整终端成功投递组合仍待操作者明确选择并验证。


## 查看与修改账号和邮件额度

普通操作者统一使用[私密输入脚本](private-setup.md)。这些操作仍由原Rust私密终端读取根和密码；参数、当前值及候选只在本人终端显示，不进入脚本结果日志。

```sh
python3 -m scripts.setup.private mail limits ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
python3 -m scripts.setup.private users limits ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
```

两者都先重新认证管理员，再输入原文件的专用根，显示当前额度；输入`SHOW`结束查看，或`CHANGE`按固定顺序修改。邮件修改可选`DEFAULT`或`CUSTOM`，账号修改逐项输入。提交前显示明确数值和新候选摘要，必须独立保存后准确回输。不会把SMTP授权码要求重新输入来修改次数，也不会发送邮件、清零已用次数或自动重试。账号配置提交的摘要属于尝试账本，账号目录的USER_HASH不变；邮件配置提交取得新MAIL_HASH，旧选定适配器及其旧挑战失效。两类摘要都不能作为认证令牌。

| 配置 | 默认 | 允许范围／单位 |
| --- | --- | --- |
| 邮件发送次数 | 8 | 每发送窗口1–8次 |
| 发送窗口 | 60 | 60–300秒 |
| 单邮箱发送冷却 | 300 | 60–300秒 |
| 验证次数 | 64 | 每验证窗口1–64次 |
| 验证窗口 | 60 | 60–300秒 |
| 单邮箱验证次数 | 5 | 每300秒1–5次 |
| 验证码有效期 | 300 | 60–300秒 |
| 每挑战尝试次数 | 5 | 1–5次 |
| 普通登录尝试次数 | 8 | 每登录窗口1–8次 |
| 登录窗口 | 60 | 60–300秒 |
| 普通密码／设备会话有效期 | 900 | 60–900秒；修改撤销原目录旧会话 |

窗口变长时，之前保留的300秒历史仍计入；降低次数可能立即拒绝后续操作。这是明确限流，无自动等待或重试。数字越界分别返回`mail_limits_*_invalid`或`user_limits_*_invalid`，不会静默使用默认值。未知提交的`*_unknown*`必须保留密文和原／候选收据再对账。

## 统一命令边界

| 需要做的事 | 人工入口 | 合并与边界 |
| --- | --- | --- |
| 首次管理员及邮件准备 | `mail setup` | 一次引导创建分离的管理员／邮件目录，再明确选择是否测试 |
| 创建或更新完整SMTP设置 | `mail configure` | `new`创建或独立MAIL_HASH更新，共用原候选事务 |
| 查看或只修改邮件运行参数 | `mail limits` | 同一入口的SHOW／CHANGE，保留SMTP私密字段及已用额度 |
| 仅完成中断初始化 | `mail finish-initialization`、`users finish-initialization` | 只完成独立选定的未使用状态；不能合并为一般修复或重置 |
| 单封测试 | `mail test` | 发送与收码验证同一次；成功须验证原验证码 |
| 管理普通账号 | `users initialize/register/recover/inspect/disable/revoke-devices/limits/media-permission/media-history` | 共用管理员认证和普通目录；具体操作明确确认 |
| 本人换邮箱 | `users change-email` | 合并原独立email终端命令；本人密码及新邮箱证明，不借管理员身份 |
| 客户端服务器及本人设备操作 | `client ...` | 连接配置和远端普通账号的原CLI owner，不转授本地管理员能力 |

上表都是`python3 -m scripts.setup.private`后的子命令。底层人工入口为server的`--mail-terminal ...`、`--users-terminal ...`及CLI的`server terminal ...`。原匿名同UID秘密通道供受信自动化控制方使用，它与人工终端有不同输入／输出契约，保留各自入口；不把根、密码或授权码改成命令行参数来合并。插件、业务授权及游客准入不属于这些配置项。

## 共享媒体政策的授予与撤销

使用已启用`media`特性的可信server构建，复用统一脚本：

```sh
python3 -m scripts.setup.private --server MEDIA_SERVER --log NEW_LOG users media-permission ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
```

先准备独立保存的管理员／账号目录选择、已审查包目录及精确包SHA256、存储引用文件及独立SHA256、稳定用户ID和记录ID／修订。原终端无回显依次读取管理员根／密码、账号目录根、上述精确对象选择、rgba或pcm类型、GRANT及1–900秒或REVOKE；核对完整目标后输入POLICY，再输入独立存储包装根。程序只认证已存在的SQLCipher存储，关闭Store后准备政策候选；在15秒子期限内独立保存并准确回输候选摘要。脚本日志仍仅含version、operation、status、exitCode，不保存账号、路径、摘要、正文或终端输入。

默认无media构建在读取秘密前明确返回media_widget_unavailable。该入口只发布精确media:共享对象的账号政策，不启动媒体服务；实际预览由可信部署装配同一Package／Store／Request并独立检查Host读与解码权限。user:私密命名空间禁止；历史64条满额时明确拒绝，可通过下述显式归档换段释放容量，不自动丢弃。查询与unknown对账仍使用原users inspect和已独立保存的原／候选选择，不能从待验文件重新学习当前摘要。完整边界和错误见[共享媒体政策终端契约](../contracts/host/accounts.md#共享媒体政策的私密终端)。

## 共享媒体历史归档与换段

```sh
python3 -m scripts.setup.private --log NEW_LOG users media-history ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
```

原私密终端读取管理员根／密码及账号目录根，随后固定顺序选择ARCHIVE或INSPECT、显式归档文件路径。无需媒体组件、Store包装根或媒体正文。归档文件父目录须已存在、属于本人且仅本人可访问，并与账号／管理员目录分开；不自动建目录、不覆盖其他归档、不扫描或删除历史。

- ARCHIVE：明确输入ARCHIVE AND REVOKE，表示保存当前非空段并撤销本段全部共享媒体授权。程序先保存认证加密的归档，显示归档摘要和新目录候选；两摘要均独立保存后，在15秒子期限内准确回输候选才发布。满64条也可操作。拒绝或中断确认保留旧目录与已保存档案；重复准备须认证同一旧段，不覆盖冲突。成功后普通账号／密码／设备和尝试预算保持，旧政策全部失效，需原media-permission重新明确授予。
- INSPECT：输入独立保存的精确归档SHA256，明确输入HISTORY后，只在本私密终端显示该段的对象／政策变更和归档来源、前段摘要、修订／时间；不输出密码、邮箱或凭据实例。查询单段不证明整链完整或全球最新。

目录内部v6、查询v3，旧未发布格式拒绝并保留密文，不自动迁移。unknown时使用独立保存的原／候选目录摘要显式重开，再查询精确归档；不从文件学习当前选择、不自动重试。脚本日志继续只含四个去隐私字段。字段布局与错误唯一见[归档契约](../contracts/host/accounts.md#共享媒体历史归档与换段)。
