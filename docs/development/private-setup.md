# 服务端配置向导与私密终端

## 第一次使用只执行这一条

校验并解压服务端归档后，在本机未共享、未录制的前台终端进入解压目录。macOS、Linux 和 Windows WSL 2 使用相同入口。运行环境只需要归档程序和所选操作的公开材料。 [服务端快速部署](../../apps/ekdys-server/README.md#快速部署)

```sh
./ekdys-server setup
```

| 选择 | 所需材料 | 结果 |
| --- | --- | --- |
| 1 只创建管理员 | 父目录已存在的新部署目录路径 | 生成管理员密文，交付恢复材料，重新登录验证 |
| 2 创建管理员并配置发信邮箱 | 新部署目录路径、独立可信的公共 SMTP CA 证书 PEM 文件 | 分别创建管理员和邮件记录，可选择单封测试 |
| 3 测试已有邮箱 | 管理员和邮件密文路径、独立保存的部署标识及两个当前摘要、公共 SMTP CA 证书 PEM 文件 | 明确确认发送并验证本次收件 |
| 0 取消 | 选项及路径、摘要输入阶段均可取消 | 退出向导 |

终端输入全程关闭回显。输入绝对路径或以 `~/` 开头的路径，含空格时直接输入。部署标识和摘要使用独立保管的 64 位小写十六进制值。已有部署请使用独立保存的原收据。首次创建要求目标目录尚不存在。

按提示输入 `PRIVATE` 确认本人私密终端，`CREATE` 确认新建。显示的根、恢复签名种子、密码及收据需独立保存，确认已保存再输入 `SAVED`。创建管理员后根据提示用刚保存的材料重新登录。完成邮件配置时按回车结束，输入 `TEST` 可选择测试。核对收件目标并输入 `SEND ONCE` 后才发送一次，收到验证码并验证成功才算收件通过。 [邮件设置及中断恢复](local-mail.md)

账号及邮件配置完成后，按[启动配置示例](local-servers.md#标准服务端启动配置)准备 TLS、服务端插件和独立校验值，再启动服务。

## 直接执行

```sh
./ekdys-server setup --help
./ekdys-server setup admin init "$HOME/ekdys-data"
```

`setup admin init` 和 `setup mail init` 都会创建新管理员。已有管理员如需补配邮件，使用 `setup mail configure`，首次配置的邮件摘要位置填 `new`。可通过 `setup users init` 初始化普通用户目录。其他操作及公开参数顺序见[账号和邮件操作](local-mail.md#统一命令边界)。

客户端连接配置、登录及设备管理由归档中的 CLI 处理。 [连接与账号操作](local-servers.md)

```sh
./ekdys-cli server terminal --help
```

## 可选操作摘要

需要诊断记录时，在 `setup` 或 `server terminal` 后添加 `--log NEW_FILE`。父目录须已存在，文件独占创建，权限为 0600。已有文件及符号链接会在执行操作前被拒绝。默认不生成摘要。

```sh
./ekdys-server setup --log "$HOME/ekdys-setup.json"
```

```json
{"version":1,"operation":"admin.init","status":"succeeded","exitCode":0}
```

摘要只包含这四个字段。操作开始前同步 `running` 和空退出码，终端恢复后记录 `succeeded` 与 0 或 `failed` 与 1。中断可能留下 `running` 或不完整的文件。客户端和服务端共用[终端摘要契约](../contracts/host/server-connections.md#宿主私密终端前端)。

| 提示 | 处理 |
| --- | --- |
| `private_terminal_required`、`terminal_foreground_required` | 在本机前台系统终端直接执行 |
| `terminal_cancelled`、`terminal_deadline` | 操作已取消或超过期限，查看当前阶段的提示及已保存的收据 |
| `terminal_summary_create_failed` | 检查新路径、父目录和权限，私密操作尚未执行 |
| `terminal_summary_failed_operation_unknown` 或其他 `unknown` 错误 | 保留现有记录及原／候选摘要，按对应操作的恢复步骤核对提交状态 |

摘要只反映终端操作结果。即使操作失败，也可能已提交部分记录或已发信。请先对账，避免重复创建、覆盖或补发。密码、邮箱、密钥、验证码和终端内容由本人保管。开发验收所需的[环境声明](external-inputs.md#开发验收环境声明)单独生成。
